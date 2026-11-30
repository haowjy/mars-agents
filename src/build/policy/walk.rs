//! The one walk over an agent's model list.
//!
//! Launch, native agent emission and plugin builds each ask a different question of one model
//! (does it route, does this harness take it, does this package name it), and each gets the
//! answer in the same order: the default, then the backups, the first that is verified wins, and
//! the first that is only unverified stands when none is. On-request entries are never chosen
//! for the caller; only `asked` runs one. The walk records what became of each entry, with a
//! slot for the reason.

use super::list::{ListEntry, ModelList, Role};

/// What one step of the walk evaluates.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Candidate<'a> {
    /// The agent has no default model: the harness picks.
    Unset,
    /// A model the caller asked for (`-m`). It runs alone.
    Asked(&'a str),
    Entry(&'a ListEntry),
}

/// What the evaluator found for one candidate.
#[derive(Debug, Clone)]
pub(crate) enum Evaluation<T> {
    /// Runs, verified.
    Eligible(T),
    /// Runs on weaker evidence: stands only when no candidate is eligible.
    Unverified(T),
    Unroutable,
}

#[derive(Debug, Clone)]
pub(crate) enum Outcome<T> {
    Evaluated(Evaluation<T>),
    /// An entry used only when asked for.
    OnRequest,
    /// An earlier candidate was chosen first.
    NotReached,
}

#[derive(Debug, Clone)]
pub(crate) struct Assessment<'a, T> {
    pub candidate: Candidate<'a>,
    pub outcome: Outcome<T>,
}

/// The candidate the walk chose, and the evaluator's value for it.
pub(crate) struct Selected<'a, T> {
    /// How many candidates were evaluated before this one: its index in a route report.
    pub position: usize,
    pub candidate: Candidate<'a>,
    pub value: T,
}

pub(crate) struct Walk<'a, T> {
    pub assessments: Vec<Assessment<'a, T>>,
    /// Index into `assessments` and whether the choice is verified.
    chosen: Option<(usize, bool)>,
}

impl<'a, T> Walk<'a, T> {
    pub(crate) fn into_selected(mut self) -> Option<Selected<'a, T>> {
        let (index, _) = self.chosen?;
        let position = self.assessments[..index]
            .iter()
            .filter(|assessment| matches!(assessment.outcome, Outcome::Evaluated(_)))
            .count();
        let Assessment { candidate, outcome } = self.assessments.swap_remove(index);
        let Outcome::Evaluated(Evaluation::Eligible(value) | Evaluation::Unverified(value)) =
            outcome
        else {
            unreachable!("a chosen assessment holds a value")
        };
        Some(Selected {
            position,
            candidate,
            value,
        })
    }
}

/// Evaluates `asked`, or else the default (`Unset` when there is none) and each backup in
/// order, stopping at the first eligible one.
pub(crate) fn walk<'a, T, E>(
    list: &'a ModelList,
    asked: Option<&'a str>,
    mut evaluate: impl FnMut(usize, Candidate<'a>) -> Result<Evaluation<T>, E>,
) -> Result<Walk<'a, T>, E> {
    let candidates: Vec<Candidate<'a>> = match asked {
        Some(model) => vec![Candidate::Asked(model)],
        None => list
            .default_entry()
            .is_none()
            .then_some(Candidate::Unset)
            .into_iter()
            .chain(list.entries().iter().map(Candidate::Entry))
            .collect(),
    };
    let mut assessments = Vec::with_capacity(candidates.len());
    let mut chosen: Option<(usize, bool)> = None;
    let mut evaluated = 0;
    for candidate in candidates {
        let on_request =
            matches!(candidate, Candidate::Entry(entry) if entry.role == Role::OnRequest);
        let outcome = if on_request {
            Outcome::OnRequest
        } else if chosen.is_some_and(|(_, verified)| verified) {
            Outcome::NotReached
        } else {
            let evaluation = evaluate(evaluated, candidate)?;
            evaluated += 1;
            match evaluation {
                Evaluation::Eligible(_) => chosen = Some((assessments.len(), true)),
                Evaluation::Unverified(_) if chosen.is_none() => {
                    chosen = Some((assessments.len(), false));
                }
                _ => {}
            }
            Outcome::Evaluated(evaluation)
        };
        assessments.push(Assessment { candidate, outcome });
    }
    Ok(Walk {
        assessments,
        chosen,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use mars_schema::agent::AgentProfile;

    fn list(frontmatter: &str) -> ModelList {
        let profile: AgentProfile =
            mars_schema::agent::read(&format!("---\nname: a\n{frontmatter}\n---\n"))
                .fields
                .expect("profile");
        ModelList::build(&profile, None, None)
    }

    fn token(candidate: Candidate<'_>) -> &str {
        match candidate {
            Candidate::Unset => "",
            Candidate::Asked(token) => token,
            Candidate::Entry(entry) => &entry.token,
        }
    }

    /// Verdicts by token: `e` eligible, `u` unverified, anything else unroutable.
    fn run(
        list: &ModelList,
        asked: Option<&str>,
        verdicts: &str,
    ) -> (Vec<String>, Option<(usize, String, bool)>) {
        let mut seen = Vec::new();
        let walked = walk::<bool, std::convert::Infallible>(list, asked, |_, candidate| {
            let name = token(candidate).to_string();
            seen.push(name.clone());
            let verdict = verdicts
                .split(',')
                .find_map(|pair| pair.strip_prefix(name.as_str())?.strip_prefix('='))
                .unwrap_or("-");
            Ok(match verdict {
                "e" => Evaluation::Eligible(true),
                "u" => Evaluation::Unverified(false),
                _ => Evaluation::Unroutable,
            })
        })
        .unwrap();
        let selected = walked.into_selected().map(|chosen| {
            (
                chosen.position,
                token(chosen.candidate).to_string(),
                chosen.value,
            )
        });
        (seen, selected)
    }

    const LIST: &str = "models: [a, {model: fable, no-fallback: true}, b, c]";

    #[test]
    fn the_first_eligible_entry_wins_and_on_request_is_skipped() {
        let (seen, selected) = run(&list(LIST), None, "a=u,fable=e,b=e,c=e");
        assert_eq!(seen, ["a", "b"]);
        assert_eq!(selected, Some((1, "b".into(), true)));
    }

    #[test]
    fn an_unverified_entry_stands_when_none_is_eligible() {
        let (seen, selected) = run(&list(LIST), None, "a=u,b=u,c=");
        assert_eq!(seen, ["a", "b", "c"]);
        assert_eq!(selected, Some((0, "a".into(), false)));
        assert_eq!(run(&list(LIST), None, "").1, None);
    }

    #[test]
    fn an_asked_model_runs_alone_even_when_the_list_has_it_on_request() {
        let (seen, selected) = run(&list(LIST), Some("fable"), "fable=e,a=e");
        assert_eq!(seen, ["fable"]);
        assert_eq!(selected, Some((0, "fable".into(), true)));
    }

    #[test]
    fn an_agent_with_no_default_starts_unset() {
        let rules = list("model-policies:\n  - {match: {alias: sonnet}}");
        let (seen, selected) = run(&rules, None, "=u,sonnet=e");
        assert_eq!(seen, ["", "sonnet"]);
        assert_eq!(selected, Some((1, "sonnet".into(), true)));
    }
}
