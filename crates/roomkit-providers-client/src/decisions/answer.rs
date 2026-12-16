//! Validate each returned value against the options or scale the caller supplied.
use roomkit_ai::classifiers::{
    Answer, ChoiceAnswer, Probabilities, Question, ScoreAnswer, YesNoAnswer,
};

/// A single decision before matching it to the corresponding RoomKit question.
#[derive(Debug)]
pub enum Judgment {
    /// Probability that a predicate holds.
    Yes(f64),
    /// The selected option and option probabilities.
    Choice(String, Probabilities),
    /// Expected level and a potentially sparse set of level probabilities.
    Score(f64, Vec<(usize, f64)>),
}

fn probability(p: f64) -> bool {
    (0.0..=1.0).contains(&p)
}

impl Judgment {
    /// Reject a mismatched kind, unknown choice, invalid level or out-of-range probability.
    pub fn answer(self, question: Question) -> Option<Answer> {
        match (question, self) {
            (Question::YesNo(_), Self::Yes(p)) if probability(p) => {
                Some(Answer::YesNo(YesNoAnswer { probability: p }))
            }
            (Question::Choice(q), Self::Choice(choice, probabilities))
                if probabilities.get(&choice).is_some()
                    && probabilities
                        .iter()
                        .all(|(name, p)| q.options.get(&name).is_some() && probability(p)) =>
            {
                Some(Answer::Choice(ChoiceAnswer {
                    choice,
                    probabilities,
                }))
            }
            (Question::Score(q), Self::Score(score, probabilities)) => {
                let highest = u32::try_from(q.levels.len().checked_sub(1)?).ok()?;
                if probabilities.is_empty() || !(0.0..=f64::from(highest)).contains(&score) {
                    return None;
                }
                let mut levels = vec![None; q.levels.len()];
                for (i, p) in probabilities {
                    if !probability(p) || levels.get_mut(i)?.replace(p).is_some() {
                        return None;
                    }
                }
                Some(Answer::Score(ScoreAnswer {
                    score,
                    probabilities: levels.into_iter().map(Option::unwrap_or_default).collect(),
                }))
            }
            _ => None,
        }
    }
}
