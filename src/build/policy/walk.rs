//! The one walk over an agent's model list.
//!
//! Launch, native agent emission and plugin builds each ask a different question of one model
//! (does it route, does this harness take it, does this package name it), and each gets the
//! answer in the same order: the default, then the backups, and the first of the best rank wins.
//! A lower-ranked entry stands only when none reaches the best rank. On-request entries are
//! never chosen for the caller; only `asked` runs one. The walk records what became of each
//! entry, with the reason when it could not run, and can also assess every entry (`assess_all`)
//! for a view that shows them all, without changing what the launch sees.
//!
//! What each kind of candidate means is defined here and nowhere else: `Unset` is the agent
//! with no default, where the harness picks the model and a native file names none. Callers
//! differ only in what they do with the chosen route.

use super::InheritedRank;
use super::list::{ListEntry, ModelList, Role};

/// What one step of the walk evaluates.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Candidate<'a> {
    /// The agent has no default model: the harness picks, and a native file names no model.
    Unset,
    /// A model the caller asked for (`-m`). It runs alone.
    Asked(&'a str),
    /// A model inherited from a source session (`--inherited-model`). Tried first when ranked
    /// above the profile, or when the agent declares no default of its own.
    Inherited(&'a str),
    Entry(&'a ListEntry),
}

impl<'a> Candidate<'a> {
    /// The model the candidate names; `None` for `Unset`.
    pub(crate) fn token(&self) -> Option<&'a str> {
        match *self {
            Self::Unset => None,
            Self::Asked(token) | Self::Inherited(token) => Some(token),
            Self::Entry(entry) => Some(entry.token.as_str()),
        }
    }
}

/// How well a runnable candidate is known to run. The walk stops at the first of the best rank;
/// until then the highest rank seen stands, the earliest of equals.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Rank {
    /// Runs on weaker evidence.
    Unverified,
    /// Runs, verified, but from the spawner's lab while the agent sets `cross-family: lab`.
    CrossFamilyLab,
    /// Runs, verified.
    Eligible,
}

impl Rank {
    const BEST: Self = Self::Eligible;
}

/// Why an entry cannot run, or what a route that runs still has to say. `code` is stable for
/// scripts; `message` is for people.
#[derive(Debug, Clone, serde::Serialize)]
pub(crate) struct Reason {
    pub code: &'static str,
    pub message: String,
}

impl Reason {
    pub(crate) fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}

/// What the evaluator found for one candidate. `detail` is what the evaluator keeps about a
/// candidate that cannot run.
#[derive(Debug, Clone)]
pub(crate) enum Evaluation<T, D = ()> {
    Routable {
        rank: Rank,
        value: T,
    },
    /// Cannot run, and why.
    Unroutable {
        reason: Reason,
        detail: D,
    },
}

impl<T, D> Evaluation<T, D> {
    pub(crate) fn eligible(value: T) -> Self {
        Self::Routable {
            rank: Rank::Eligible,
            value,
        }
    }

    pub(crate) fn cross_family_lab(value: T) -> Self {
        Self::Routable {
            rank: Rank::CrossFamilyLab,
            value,
        }
    }

    pub(crate) fn unverified(value: T) -> Self {
        Self::Routable {
            rank: Rank::Unverified,
            value,
        }
    }

    /// Cannot run, for no reason a view tells apart.
    #[cfg(test)]
    pub(crate) fn unroutable(message: impl Into<String>) -> Self
    where
        D: Default,
    {
        Self::Unroutable {
            reason: Reason::new("no_route", message),
            detail: D::default(),
        }
    }
}

/// What became of a candidate in the launch's walk. Only `Evaluated` candidates are the launch's:
/// its route report, choice and exhaustion reasons see them alone. With `assess_all` the others
/// carry an evaluation too, for a view to show and nothing else.
#[derive(Debug, Clone)]
pub(crate) enum Outcome<T, D> {
    Evaluated(Evaluation<T, D>),
    /// An entry used only when asked for; a launch skips it.
    OnRequest(Option<Evaluation<T, D>>),
    /// An earlier candidate was chosen first.
    NotReached(Option<Evaluation<T, D>>),
}

impl<T, D> Outcome<T, D> {
    /// The evaluation, the launch's or a view's; `None` when the walk did not evaluate it.
    pub(crate) fn into_evaluation(self) -> Option<Evaluation<T, D>> {
        match self {
            Self::Evaluated(evaluation) => Some(evaluation),
            Self::OnRequest(evaluation) | Self::NotReached(evaluation) => evaluation,
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) struct Assessment<'a, T, D> {
    pub candidate: Candidate<'a>,
    pub outcome: Outcome<T, D>,
}

/// The candidate the walk chose, and the evaluator's value for it.
pub(crate) struct Selected<'a, T> {
    /// How many candidates were evaluated before this one: its index in a route report.
    pub position: usize,
    #[cfg(test)]
    pub candidate: Candidate<'a>,
    #[cfg(not(test))]
    _marker: std::marker::PhantomData<&'a ()>,
    pub value: T,
}

pub(crate) struct Walk<'a, T, D = ()> {
    pub assessments: Vec<Assessment<'a, T, D>>,
    /// Index into `assessments`.
    chosen: Option<usize>,
}

impl<'a, T, D> Walk<'a, T, D> {
    /// Each candidate evaluated, in order.
    pub(crate) fn evaluations(&self) -> impl Iterator<Item = &Evaluation<T, D>> {
        self.assessments
            .iter()
            .filter_map(|assessment| match &assessment.outcome {
                Outcome::Evaluated(evaluation) => Some(evaluation),
                _ => None,
            })
    }

    /// Why each candidate that could not run did not, in order.
    pub(crate) fn unroutable_reasons(&self) -> impl Iterator<Item = (Candidate<'a>, &Reason)> {
        self.assessments
            .iter()
            .filter_map(|assessment| match &assessment.outcome {
                Outcome::Evaluated(Evaluation::Unroutable { reason, .. }) => {
                    Some((assessment.candidate, reason))
                }
                _ => None,
            })
    }

    /// Index into `assessments` of the candidate chosen.
    pub(crate) fn chosen_index(&self) -> Option<usize> {
        self.chosen
    }

    /// The first candidate evaluated by the launch and its evaluation, if any.
    pub(crate) fn first_evaluated(&self) -> Option<(Candidate<'a>, &Evaluation<T, D>)> {
        self.assessments
            .iter()
            .find_map(|assessment| match &assessment.outcome {
                Outcome::Evaluated(evaluation) => Some((assessment.candidate, evaluation)),
                _ => None,
            })
    }

    /// The rank of the first candidate evaluated by the launch, if it was routable.
    pub(crate) fn first_evaluated_rank(&self) -> Option<Rank> {
        match self.evaluations().next()? {
            Evaluation::Routable { rank, .. } => Some(*rank),
            Evaluation::Unroutable { .. } => None,
        }
    }

    pub(crate) fn into_selected(mut self) -> Option<Selected<'a, T>> {
        let index = self.chosen?;
        let position = self.assessments[..index]
            .iter()
            .filter(|assessment| matches!(assessment.outcome, Outcome::Evaluated(_)))
            .count();
        let Assessment {
            #[cfg(test)]
            candidate,
            outcome,
            ..
        } = self.assessments.swap_remove(index);
        let Outcome::Evaluated(Evaluation::Routable { value, .. }) = outcome else {
            unreachable!("a chosen assessment holds a value")
        };
        Some(Selected {
            position,
            #[cfg(test)]
            candidate,
            #[cfg(not(test))]
            _marker: std::marker::PhantomData,
            value,
        })
    }
}

/// Evaluates `asked`, or else `inherited` (when it ranks above the profile, or when the agent sets
/// no default of its own) followed by the default (`Unset` when there is none) and each
/// backup in order, stopping at the first of the best rank. `assess_all` also evaluates the rest,
/// on-request entries included, for a view; the launch's walk is the same with or without it.
pub(crate) fn walk<'a, T, D, E>(
    list: &'a ModelList,
    asked: Option<&'a str>,
    inherited: Option<(&'a str, InheritedRank)>,
    assess_all: bool,
    mut evaluate: impl FnMut(Candidate<'a>) -> Result<Evaluation<T, D>, E>,
) -> Result<Walk<'a, T, D>, E> {
    let candidates: Vec<Candidate<'a>> = match asked {
        Some(model) => vec![Candidate::Asked(model)],
        None => {
            let inherited_candidate = inherited
                .filter(|(_, rank)| {
                    *rank == InheritedRank::AboveProfile || !list.agent_has_default()
                })
                .map(|(model, _)| Candidate::Inherited(model));
            if let Some(inherited_candidate) = inherited_candidate {
                std::iter::once(inherited_candidate)
                    .chain(list.entries().iter().map(Candidate::Entry))
                    .chain(list.default_entry().is_none().then_some(Candidate::Unset))
                    .collect()
            } else {
                list.default_entry()
                    .is_none()
                    .then_some(Candidate::Unset)
                    .into_iter()
                    .chain(list.entries().iter().map(Candidate::Entry))
                    .collect()
            }
        }
    };
    let mut assessments = Vec::with_capacity(candidates.len());
    let mut chosen: Option<(usize, Rank)> = None;
    for candidate in candidates {
        let on_request =
            matches!(candidate, Candidate::Entry(entry) if entry.role == Role::OnRequest);
        let outcome = if on_request || chosen.is_some_and(|(_, rank)| rank == Rank::BEST) {
            let shown = if assess_all {
                Some(evaluate(candidate)?)
            } else {
                None
            };
            if on_request {
                Outcome::OnRequest(shown)
            } else {
                Outcome::NotReached(shown)
            }
        } else {
            let evaluation = evaluate(candidate)?;
            if let Evaluation::Routable { rank, .. } = &evaluation
                && chosen.is_none_or(|(_, best)| *rank > best)
            {
                chosen = Some((assessments.len(), *rank));
            }
            Outcome::Evaluated(evaluation)
        };
        assessments.push(Assessment { candidate, outcome });
    }
    Ok(Walk {
        assessments,
        chosen: chosen.map(|(index, _)| index),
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
        ModelList::build(&profile, &[], None)
    }

    fn token(candidate: Candidate<'_>) -> &str {
        match candidate {
            Candidate::Unset => "",
            Candidate::Asked(token) | Candidate::Inherited(token) => token,
            Candidate::Entry(entry) => &entry.token,
        }
    }

    /// Verdicts by token: `e` eligible, `u` unverified, anything else unroutable.
    fn run(
        list: &ModelList,
        asked: Option<&str>,
        verdicts: &str,
    ) -> (Vec<String>, Option<(usize, String, bool)>) {
        let (seen, walked) = run_walk(list, asked, false, verdicts);
        let selected = walked.into_selected().map(|chosen| {
            (
                chosen.position,
                token(chosen.candidate).to_string(),
                chosen.value,
            )
        });
        (seen, selected)
    }

    fn run_walk<'a>(
        list: &'a ModelList,
        asked: Option<&'a str>,
        assess_all: bool,
        verdicts: &str,
    ) -> (Vec<String>, Walk<'a, bool>) {
        let mut seen = Vec::new();
        let walked = walk::<bool, (), std::convert::Infallible>(
            list,
            asked,
            None,
            assess_all,
            |candidate| {
                let name = token(candidate).to_string();
                seen.push(name.clone());
                let verdict = verdicts
                    .split(',')
                    .find_map(|pair| pair.strip_prefix(name.as_str())?.strip_prefix('='))
                    .unwrap_or("-");
                Ok(match verdict {
                    "e" => Evaluation::eligible(true),
                    "u" => Evaluation::unverified(false),
                    _ => Evaluation::unroutable(format!("{name} does not run")),
                })
            },
        )
        .unwrap();
        (seen, walked)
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

    #[test]
    fn assessing_all_evaluates_every_entry_and_still_skips_on_request_for_the_choice() {
        let list = list(LIST);
        let (seen, walked) = run_walk(&list, None, true, "a=e,fable=e,b=e,c=u");
        assert_eq!(seen, ["a", "fable", "b", "c"]);
        let reasons: Vec<_> = walked.unroutable_reasons().collect();
        assert!(reasons.is_empty());
        assert_eq!(walked.into_selected().unwrap().position, 0);
    }

    #[test]
    fn an_unroutable_entry_gives_its_reason_and_the_walk_goes_on() {
        let list = list(LIST);
        let (seen, walked) = run_walk(&list, None, false, "a=,b=e");
        assert_eq!(seen, ["a", "b"]);
        let reasons: Vec<_> = walked
            .unroutable_reasons()
            .map(|(candidate, reason)| (token(candidate).to_string(), reason.message.clone()))
            .collect();
        assert_eq!(reasons, [("a".to_string(), "a does not run".to_string())]);
        assert_eq!(walked.into_selected().unwrap().position, 1);
    }
}
