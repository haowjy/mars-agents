//! The one walk over an agent's model list.
//!
//! Launch, native agent emission and plugin builds each ask a different question of one model
//! (does it route, does this harness take it, does this package name it), and each gets the
//! answer in the same order: the default, then the backups, and the first of the best rank wins.
//! A lower-ranked entry stands only when none reaches the best rank. On-request entries are
//! never chosen for the caller; only `asked` runs one. The walk records what became of each
//! entry, with the reason when it could not run, and can assess every entry (`assess_all`)
//! for a view that shows them all.
//!
//! Two passes, when a limit is set: pass 1 evaluates `Pass::Listed`, where the evaluator passes
//! over an entry that is outside `harness_order` or `catalog_providers` and routes the rest among
//! the listed harnesses only; pass 2 runs only when pass 1 chose nothing, evaluating every entry
//! again under `Pass::Any`, with no limit. So an inside entry that is unverified beats an
//! outside one, and an agent is not left with nothing while some entry could run. A pass-2
//! evaluation replaces the entry's pass-1 one, which keeps one report row per entry.
//!
//! What each kind of candidate means is defined here and nowhere else: `Unset` is the agent
//! with no default, where the harness picks the model and a native file names none. Callers
//! differ only in what they do with the chosen route.

use super::list::{ListEntry, ModelList, Role};
use crate::routing::report::PassedOverReport;

/// What one step of the walk evaluates.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Candidate<'a> {
    /// The agent has no default model: the harness picks, and a native file names no model.
    Unset,
    /// A model the caller asked for (`-m`). It runs alone.
    Asked(&'a str),
    Entry(&'a ListEntry),
}

impl<'a> Candidate<'a> {
    /// The model the candidate names; `None` for `Unset`.
    pub(crate) fn token(&self) -> Option<&'a str> {
        match *self {
            Self::Unset => None,
            Self::Asked(token) => Some(token),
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
    /// For `passed_over`: the setting, the harness or provider outside it, and the file.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub passed_over: Option<PassedOverReport>,
}

impl Reason {
    pub(crate) fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            passed_over: None,
        }
    }

    /// Set aside in pass 1: a list leaves the entry out, or (`setting: catalog`) a pattern alias
    /// matched no row of the catalog the lists leave in, which no list excluded. Pass 2 takes
    /// the entry up again.
    pub(crate) fn passed_over(outside: PassedOverReport) -> Self {
        Self {
            code: if outside.setting == "catalog" {
                NO_CATALOG_MATCH
            } else {
                PASSED_OVER
            },
            message: outside.to_string(),
            passed_over: Some(outside),
        }
    }

    /// Whether pass 1 set the entry aside for pass 2.
    fn deferred(&self) -> bool {
        matches!(self.code, PASSED_OVER | NO_CATALOG_MATCH)
    }
}

const PASSED_OVER: &str = "passed_over";
const NO_CATALOG_MATCH: &str = "no_catalog_match";

/// Which entries an evaluation may take.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Pass {
    /// Pass 1: only what the user's lists leave in.
    Listed,
    /// Pass 2, and every launch with nothing to pass over: no limit.
    Any,
}

/// What the evaluator found for one candidate.
#[derive(Debug, Clone)]
pub(crate) enum Evaluation<T> {
    Routable {
        rank: Rank,
        value: T,
    },
    /// Cannot run, and why.
    Unroutable {
        reason: Reason,
    },
}

impl<T> Evaluation<T> {
    pub(crate) fn eligible(value: T) -> Self {
        Self::Routable {
            rank: Rank::Eligible,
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
    pub(crate) fn unroutable(message: impl Into<String>) -> Self {
        Self::Unroutable {
            reason: Reason::new("no_route", message),
        }
    }

    pub(crate) fn deferred(reason: Reason) -> Self {
        Self::Unroutable { reason }
    }
}

#[derive(Debug, Clone)]
pub(crate) enum Outcome<T> {
    Evaluated(Evaluation<T>),
    /// An entry used only when asked for, and not assessed.
    OnRequest,
    /// An earlier candidate was chosen first.
    NotReached,
}

#[derive(Debug, Clone)]
pub(crate) struct Assessment<'a, T> {
    pub candidate: Candidate<'a>,
    pub outcome: Outcome<T>,
    /// Why pass 1 set the entry aside, kept when pass 2 then evaluated it.
    pub deferred: Option<Reason>,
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
    /// The last pass that ran; the one that chose, when something was chosen.
    pub pass: Pass,
    /// Index into `assessments`.
    chosen: Option<usize>,
}

impl<'a, T> Walk<'a, T> {
    /// Why each candidate that could not run, or was passed over, did not, in order.
    pub(crate) fn unroutable_reasons(&self) -> impl Iterator<Item = (Candidate<'a>, &Reason)> {
        self.assessments
            .iter()
            .filter_map(|assessment| match &assessment.outcome {
                Outcome::Evaluated(Evaluation::Unroutable { reason }) => {
                    Some((assessment.candidate, reason))
                }
                _ => None,
            })
    }

    pub(crate) fn chose(&self) -> bool {
        self.chosen.is_some()
    }

    pub(crate) fn into_selected(mut self) -> Option<Selected<'a, T>> {
        let index = self.chosen?;
        let position = self.assessments[..index]
            .iter()
            .filter(|assessment| matches!(assessment.outcome, Outcome::Evaluated(_)))
            .count();
        let Assessment {
            candidate, outcome, ..
        } = self.assessments.swap_remove(index);
        let Outcome::Evaluated(Evaluation::Routable { value, .. }) = outcome else {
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
/// order, stopping at the first of the best rank unless `assess_all`, which evaluates every
/// entry, on-request ones included (they are still never chosen).
///
/// The evaluator gets the entry's position among the evaluated ones, which a pass-2 call for the
/// same entry repeats. Pass 2 runs when pass 1 chose nothing and either `limited` (the caller
/// restricts routing in pass 1) or an entry was passed over.
pub(crate) fn walk<'a, T, E>(
    list: &'a ModelList,
    asked: Option<&'a str>,
    assess_all: bool,
    limited: bool,
    mut evaluate: impl FnMut(usize, Candidate<'a>, Pass) -> Result<Evaluation<T>, E>,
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
    let mut scan = |pass: Pass| -> Result<Walk<'a, T>, E> {
        let mut assessments = Vec::with_capacity(candidates.len());
        let mut chosen: Option<(usize, Rank)> = None;
        let mut evaluated = 0;
        for &candidate in &candidates {
            let on_request =
                matches!(candidate, Candidate::Entry(entry) if entry.role == Role::OnRequest);
            let outcome = if on_request && !assess_all {
                Outcome::OnRequest
            } else if !assess_all && chosen.is_some_and(|(_, rank)| rank == Rank::BEST) {
                Outcome::NotReached
            } else {
                let evaluation = evaluate(evaluated, candidate, pass)?;
                evaluated += 1;
                if let Evaluation::Routable { rank, .. } = &evaluation
                    && !on_request
                    && chosen.is_none_or(|(_, best)| *rank > best)
                {
                    chosen = Some((assessments.len(), *rank));
                }
                Outcome::Evaluated(evaluation)
            };
            assessments.push(Assessment {
                candidate,
                outcome,
                deferred: None,
            });
        }
        Ok(Walk {
            assessments,
            pass,
            chosen: chosen.map(|(index, _)| index),
        })
    };
    let first = scan(Pass::Listed)?;
    let deferred = |walked: &Walk<'a, T>| -> Vec<Option<Reason>> {
        walked
            .assessments
            .iter()
            .map(|assessment| match &assessment.outcome {
                Outcome::Evaluated(Evaluation::Unroutable { reason }) if reason.deferred() => {
                    Some(reason.clone())
                }
                _ => None,
            })
            .collect()
    };
    let deferred_first = deferred(&first);
    if first.chosen.is_none() && (limited || deferred_first.iter().any(Option::is_some)) {
        let mut second = scan(Pass::Any)?;
        for (assessment, reason) in second.assessments.iter_mut().zip(deferred_first) {
            assessment.deferred = reason;
        }
        Ok(second)
    } else {
        Ok(first)
    }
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
        let walked = walk::<bool, std::convert::Infallible>(
            list,
            asked,
            assess_all,
            false,
            |_, candidate, _| {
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

    type Chosen = (usize, String, Pass);

    /// Tokens starting with `x` are outside in pass 1; verdicts as in `run`.
    fn run_passes(
        list: &ModelList,
        limited: bool,
        verdicts: &str,
    ) -> (Vec<(String, Pass)>, Option<Chosen>) {
        let mut seen = Vec::new();
        let walked = walk::<bool, std::convert::Infallible>(
            list,
            None,
            false,
            limited,
            |_, candidate, pass| {
                let name = token(candidate).to_string();
                seen.push((name.clone(), pass));
                if pass == Pass::Listed && name.starts_with('x') {
                    return Ok(Evaluation::deferred(Reason::passed_over(
                        PassedOverReport {
                            setting: "harness_order",
                            outside: Some(name.clone()),
                            file: None,
                            replaces: None,
                        },
                    )));
                }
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
        let pass = walked.pass;
        let chosen = walked
            .into_selected()
            .map(|chosen| (chosen.position, token(chosen.candidate).to_string(), pass));
        (seen, chosen)
    }

    #[test]
    fn an_inside_entry_that_is_unverified_beats_an_outside_one() {
        let (seen, chosen) = run_passes(&list("models: [xa, b]"), true, "xa=e,b=u");
        assert_eq!(
            seen,
            [("xa".into(), Pass::Listed), ("b".into(), Pass::Listed)]
        );
        assert_eq!(chosen, Some((1, "b".into(), Pass::Listed)));
    }

    #[test]
    fn with_everything_outside_the_first_runnable_entry_runs_in_pass_two() {
        let (seen, chosen) = run_passes(&list("models: [xa, xb, xc]"), true, "xa=,xb=u,xc=e");
        assert_eq!(seen.len(), 6);
        assert!(seen[3..].iter().all(|(_, pass)| *pass == Pass::Any));
        assert_eq!(chosen, Some((2, "xc".into(), Pass::Any)));
    }

    #[test]
    fn pass_two_runs_when_the_limit_left_an_inside_entry_unroutable() {
        let (seen, chosen) = run_passes(&list("models: [a]"), true, "a=");
        assert_eq!(chosen, None);
        assert_eq!(seen.len(), 2);
    }

    #[test]
    fn nothing_is_walked_twice_without_a_limit_or_a_passed_over_entry() {
        let (seen, chosen) = run_passes(&list("models: [a, b]"), false, "a=,b=");
        assert_eq!(seen.len(), 2);
        assert_eq!(chosen, None);
    }
}
