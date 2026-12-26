//! What the pairing dialog shows, from the daemon's pairing state and what the user did in this window.

use crate::format;
use crate::strings;
use crate::text;
use lk_proto::ipc::{PairStage, Pairing};

#[derive(Debug, Clone, PartialEq)]
pub enum Page {
    /// `None` = time is not known yet.
    Waiting {
        closes_in: Option<String>,
    },
    /// A decision must name `attempt`: it stands for exactly this code.
    Compare {
        phone: String,
        code: String,
        attempt: String,
    },
    Confirmed {
        phone: String,
        code: String,
        attempt: String,
    },
    Done {
        phone: String,
    },
    Failed {
        reason: String,
    },
}

/// One run of the dialog.
#[derive(Default)]
pub struct Flow {
    /// Old states of an earlier pairing are ignored until the daemon has opened this one.
    opened: bool,
    until: Option<u64>,
    /// The attempt that was seen last, and its code.
    attempt: Option<String>,
    code: String,
    /// The end of this run. "Try again" leaves it, and so does a phone that tries again while pairing is still open.
    ended: Option<Page>,
}

impl Flow {
    pub fn opened(&mut self) {
        self.opened = true;
    }

    pub fn declined(&mut self) {
        self.ended = Some(Page::Failed { reason: strings::PAIR_NO_MATCH.into() });
    }

    pub fn failed(&mut self, reason: &str) {
        self.ended = Some(Page::Failed { reason: reason.into() });
    }

    pub fn page(&mut self, pairing: &Pairing, now_ms: u64) -> Page {
        if let Some(ended) = &self.ended {
            let tries_again = self.opened
                && pairing.open
                && pairing.attempt.is_some()
                && pairing.attempt != self.attempt
                && !matches!(pairing.stage, PairStage::Done | PairStage::Failed);
            if !tries_again || matches!(ended, Page::Done { .. }) {
                return ended.clone();
            }
            self.ended = None;
        }
        if !self.opened {
            return Page::Waiting { closes_in: None };
        }
        self.until = pairing.until.or(self.until);
        if pairing.attempt.is_some() && pairing.attempt != self.attempt {
            self.attempt.clone_from(&pairing.attempt);
            self.code.clear(); // a code never outlives its attempt
        }
        let phone = text::name_or(pairing.phone_name.as_deref().unwrap_or_default(), strings::A_PHONE);
        let page = match pairing.stage {
            PairStage::Done => Page::Done { phone },
            PairStage::Failed => Page::Failed { reason: self.reason(pairing, now_ms) },
            _ if !pairing.open || self.is_over(now_ms) => Page::Failed { reason: self.closed_reason(now_ms) },
            PairStage::Waiting => {
                Page::Waiting { closes_in: self.until.map(|until| format::countdown(until.saturating_sub(now_ms))) }
            }
            PairStage::Compare | PairStage::Confirmed => {
                let code = format::code(pairing.code.as_deref().unwrap_or_default());
                if !code.is_empty() {
                    self.code = code;
                }
                let code = self.code.clone();
                match pairing.attempt.clone() {
                    // Without a code there is nothing to compare, so there must be nothing to confirm either.
                    Some(attempt) if !code.is_empty() => match pairing.stage {
                        PairStage::Compare => Page::Compare { phone, code, attempt },
                        _ => Page::Confirmed { phone, code, attempt },
                    },
                    _ => Page::Failed { reason: strings::PAIR_FAILED.into() },
                }
            }
        };
        if matches!(page, Page::Done { .. } | Page::Failed { .. }) {
            self.ended = Some(page.clone());
        }
        page
    }

    fn is_over(&self, now_ms: u64) -> bool {
        self.until.is_some_and(|until| until <= now_ms)
    }

    fn closed_reason(&self, now_ms: u64) -> String {
        // The daemon may notice the end of the time a little before this clock does.
        if self.is_over(now_ms + 1500) { strings::PAIR_TIMEOUT.into() } else { strings::PAIR_CLOSED.into() }
    }

    fn reason(&self, pairing: &Pairing, now_ms: u64) -> String {
        let told = text::sentence(pairing.error.as_deref().unwrap_or_default());
        match told.is_empty() {
            false => told,
            true if self.is_over(now_ms) => strings::PAIR_TIMEOUT.into(),
            true => strings::PAIR_FAILED.into(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: u64 = 1_000_000;

    fn open(stage: PairStage) -> Pairing {
        Pairing {
            open: true,
            until: Some(NOW + 161_000),
            stage,
            attempt: Some("a1".into()),
            code: Some("012345".into()),
            phone_name: Some("Pixel 8".into()),
            error: None,
        }
    }

    fn started() -> Flow {
        let mut flow = Flow::default();
        flow.opened();
        flow
    }

    #[test]
    fn the_normal_way() {
        let mut flow = started();
        assert_eq!(flow.page(&open(PairStage::Waiting), NOW), Page::Waiting { closes_in: Some("2:41".into()) });
        let (phone, code) = ("Pixel 8".to_owned(), "012 345".to_owned());
        let compare = Page::Compare { phone: phone.clone(), code: code.clone(), attempt: "a1".into() };
        assert_eq!(flow.page(&open(PairStage::Compare), NOW), compare);
        let confirmed = Page::Confirmed { phone: phone.clone(), code, attempt: "a1".into() };
        assert_eq!(flow.page(&Pairing { code: None, ..open(PairStage::Confirmed) }, NOW), confirmed);
        let closed = Pairing { open: false, until: None, ..open(PairStage::Done) };
        assert_eq!(flow.page(&closed, NOW), Page::Done { phone: phone.clone() });
        assert_eq!(flow.page(&Pairing::default(), NOW), Page::Done { phone });
    }

    #[test]
    fn an_earlier_result_is_not_shown() {
        let mut flow = Flow::default();
        assert_eq!(flow.page(&open(PairStage::Done), NOW), Page::Waiting { closes_in: None });
        assert_eq!(flow.page(&open(PairStage::Compare), NOW), Page::Waiting { closes_in: None });
    }

    fn failure(page: Page) -> String {
        match page {
            Page::Failed { reason } => reason,
            other => format!("{other:?}"),
        }
    }

    #[test]
    fn failures_have_a_reason_and_stay() {
        let told = Pairing { error: Some("The phone cancelled".into()), ..open(PairStage::Failed) };
        let mut flow = started();
        assert_eq!(failure(flow.page(&told, NOW)), "The phone cancelled.");
        assert_eq!(failure(flow.page(&open(PairStage::Waiting), NOW)), "The phone cancelled.");

        assert_eq!(failure(started().page(&open(PairStage::Failed), NOW)), strings::PAIR_FAILED);
        assert_eq!(failure(started().page(&open(PairStage::Waiting), NOW + 161_000)), strings::PAIR_TIMEOUT);

        let mut flow = started();
        flow.page(&open(PairStage::Waiting), NOW);
        assert_eq!(failure(flow.page(&Pairing::default(), NOW + 5_000)), strings::PAIR_CLOSED);
        let mut flow = started();
        flow.page(&open(PairStage::Waiting), NOW);
        assert_eq!(failure(flow.page(&Pairing::default(), NOW + 160_500)), strings::PAIR_TIMEOUT);

        let mut flow = started();
        flow.page(&open(PairStage::Compare), NOW);
        flow.declined();
        assert_eq!(failure(flow.page(&open(PairStage::Compare), NOW)), strings::PAIR_NO_MATCH);
    }

    #[test]
    fn nothing_to_confirm_without_a_valid_code() {
        for code in [None, Some(""), Some("12345"), Some("abcdef")] {
            let pairing = Pairing { code: code.map(Into::into), ..open(PairStage::Compare) };
            assert_eq!(failure(started().page(&pairing, NOW)), strings::PAIR_FAILED);
        }
        let nameless = Pairing { attempt: None, ..open(PairStage::Compare) };
        assert_eq!(failure(started().page(&nameless, NOW)), strings::PAIR_FAILED);
    }

    #[test]
    fn a_code_belongs_to_its_attempt() {
        let mut flow = started();
        flow.page(&open(PairStage::Compare), NOW);
        let other = Pairing { attempt: Some("a2".into()), code: Some("654321".into()), ..open(PairStage::Compare) };
        let page = Page::Compare { phone: "Pixel 8".into(), code: "654 321".into(), attempt: "a2".into() };
        assert_eq!(flow.page(&other, NOW), page);
        // The code of the attempt before is never shown for this one.
        let third = Pairing { attempt: Some("a3".into()), code: None, ..open(PairStage::Compare) };
        assert_eq!(failure(flow.page(&third, NOW)), strings::PAIR_FAILED);
    }

    #[test]
    fn the_phone_can_try_again_while_pairing_is_open() {
        let mut flow = started();
        flow.page(&open(PairStage::Compare), NOW);
        flow.declined();
        assert_eq!(failure(flow.page(&open(PairStage::Failed), NOW)), strings::PAIR_NO_MATCH);
        let again = Pairing { attempt: Some("a2".into()), code: None, ..open(PairStage::Waiting) };
        assert!(matches!(flow.page(&again, NOW), Page::Waiting { .. }));
        let compare = Pairing { attempt: Some("a2".into()), ..open(PairStage::Compare) };
        assert!(matches!(flow.page(&compare, NOW), Page::Compare { attempt, .. } if attempt == "a2"));
        // But not after pairing was closed.
        flow.page(&Pairing::default(), NOW);
        let closed = Pairing { open: false, attempt: Some("a3".into()), ..open(PairStage::Compare) };
        assert_eq!(failure(flow.page(&closed, NOW)), strings::PAIR_CLOSED);
    }
}
