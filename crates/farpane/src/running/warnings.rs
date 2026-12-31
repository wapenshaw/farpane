//! What the user has to be told about Macs whose windows are gone. It stays until they
//! close it, however many start windows come and go.

use gpui::SharedString;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum About {
    /// It should have been locked when the user left, and may not be.
    Lock,
    /// macOS did not bring its monitors back.
    Monitors,
}

/// Whether the user can have read it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Shown {
    /// Nothing has shown it yet.
    No,
    /// Nothing could: no start window opened, and no message box either. The next start
    /// window shows it, and nothing waits for that.
    Failed,
    /// The start window that is open shows it.
    Now,
    /// One that is closed did. What none has shown comes before it.
    Before,
}

struct Warning {
    /// Tells it from a later one about the same.
    number: u64,
    /// The Mac's ID.
    id: String,
    about: About,
    /// The Mac's name for a lock, as several are told in one sentence, or else all of it.
    text: String,
    shown: Shown,
}

#[derive(Default)]
pub struct Warnings {
    all: Vec<Warning>,
    /// How many there have been.
    count: u64,
}

/// The Macs with these names may not be locked.
fn not_locked(names: &[&str]) -> Option<String> {
    let (last, others) = names.split_last()?;
    Some(match others {
        [] => {
            format!("{last} may not be locked. It did not confirm that it got the keys for that.")
        }
        others => format!(
            "{} and {last} may not be locked. They did not confirm that they got the keys for that.",
            others.join(", ")
        ),
    })
}

impl Warnings {
    pub fn not_locked(&mut self, id: String, name: String) {
        self.add(id, About::Lock, name);
    }

    pub fn monitors(&mut self, id: String, text: String) {
        self.add(id, About::Monitors, text);
    }

    /// Only the last word on one thing about a Mac counts.
    fn add(&mut self, id: String, about: About, text: String) {
        self.all.retain(|old| (&old.id, old.about) != (&id, about));
        self.count += 1;
        self.all.push(Warning {
            number: self.count,
            id,
            about,
            text,
            shown: Shown::No,
        });
    }

    /// The Mac is open again, so nothing of it is true any more.
    pub fn forget(&mut self, id: &str) {
        self.all.retain(|warning| warning.id != id);
    }

    /// What the start window tells now: every Mac that may not be locked at once, and then
    /// the others one by one. What an earlier start window has shown comes after all that
    /// none has. Otherwise it would hide the rest from each start window that comes for it.
    fn is_told(&self) -> impl Fn(&Warning) -> bool + use<> {
        let order = |warning: &&Warning| {
            let is_new = warning.shown != Shown::Before;
            (!is_new, warning.about != About::Lock)
        };
        let first = self.all.iter().min_by_key(order);
        let first = first.map(|first| (first.about, first.number));
        move |warning| match first {
            Some((About::Lock, _)) => warning.about == About::Lock,
            Some((About::Monitors, number)) => warning.number == number,
            None => false,
        }
    }

    pub fn says(&self) -> Option<SharedString> {
        let is_told = self.is_told();
        let told: Vec<_> = self.all.iter().filter(|warning| is_told(warning)).collect();
        let texts: Vec<_> = told.iter().map(|warning| warning.text.as_str()).collect();
        match told.first()?.about {
            About::Lock => not_locked(&texts).map(Into::into),
            About::Monitors => Some(texts[0].to_owned().into()),
        }
    }

    /// The start window shows what [`Self::says`] says.
    pub fn heard(&mut self) {
        let is_told = self.is_told();
        let told = self.all.iter_mut().filter(|warning| is_told(warning));
        told.for_each(|warning| warning.shown = Shown::Now);
    }

    /// The start window is closed. The user may not have closed what it told.
    pub fn start_closed(&mut self) {
        for warning in &mut self.all {
            if warning.shown == Shown::Now {
                warning.shown = Shown::Before;
            }
        }
    }

    /// Something has not been shown, and nobody tried yet.
    pub fn is_unheard(&self) -> bool {
        self.all.iter().any(|warning| warning.shown == Shown::No)
    }

    /// Among that is a Mac that may not be locked, which does not wait for a start window.
    pub fn is_unlocked_unheard(&self) -> bool {
        let mut locks = self.all.iter().filter(|it| it.about == About::Lock);
        locks.any(|warning| warning.shown == Shown::No)
    }

    /// The user closes what is told. What came since it was drawn stays.
    pub fn close(&mut self) {
        let is_told = self.is_told();
        self.all
            .retain(|warning| !(is_told(warning) && warning.shown == Shown::Now));
    }

    /// Everything that no start window has shown, with a paragraph for each thing, and the
    /// numbers of what is in there.
    pub fn unshown(&self) -> (Vec<String>, Vec<u64>) {
        let unshown = |about| {
            let all = self.all.iter().filter(move |it| it.about == about);
            all.filter(|warning| matches!(warning.shown, Shown::No | Shown::Failed))
        };
        let locks: Vec<_> = unshown(About::Lock).map(|it| it.text.as_str()).collect();
        let monitors = unshown(About::Monitors).map(|warning| warning.text.clone());
        let numbers = unshown(About::Lock).chain(unshown(About::Monitors));
        (
            not_locked(&locks).into_iter().chain(monitors).collect(),
            numbers.map(|warning| warning.number).collect(),
        )
    }

    /// The user has read these where there was no start window.
    pub fn read(&mut self, numbers: &[u64]) {
        self.all
            .retain(|warning| !numbers.contains(&warning.number));
    }

    /// These could not be shown there either.
    pub fn could_not_show(&mut self, numbers: &[u64]) {
        for warning in &mut self.all {
            if warning.shown == Shown::No && numbers.contains(&warning.number) {
                warning.shown = Shown::Failed;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn told(warnings: &Warnings) -> String {
        warnings.says().unwrap_or_default().into()
    }

    #[test]
    fn every_mac_that_may_not_be_locked_is_named_at_once() {
        let mut warnings = Warnings::default();
        assert!(warnings.says().is_none() && !warnings.is_unheard());
        warnings.monitors("d".into(), "The monitors of D.".into());
        warnings.not_locked("a".into(), "Studio".into());
        assert!(told(&warnings).starts_with("Studio may not be locked. It did"));
        warnings.not_locked("b".into(), "Office".into());
        assert!(told(&warnings).starts_with("Studio and Office may not be locked. They did"));
        warnings.not_locked("c".into(), "Attic".into());
        // The same Mac once more is the same warning.
        warnings.not_locked("a".into(), "Studio".into());
        assert!(told(&warnings).starts_with("Office, Attic and Studio may not"));
        warnings.heard();
        warnings.close();
        assert_eq!(told(&warnings), "The monitors of D.");
        assert!(warnings.is_unheard());
        warnings.heard();
        assert!(!warnings.is_unheard());
        warnings.close();
        assert!(warnings.says().is_none());
    }

    #[test]
    fn what_comes_while_the_user_closes_the_last_one_stays() {
        let mut warnings = Warnings::default();
        warnings.not_locked("a".into(), "Studio".into());
        warnings.heard();
        warnings.not_locked("b".into(), "Office".into());
        warnings.close();
        assert!(told(&warnings).starts_with("Office may not be locked."));
    }

    #[test]
    fn a_mac_that_is_open_again_is_not_warned_about() {
        let mut warnings = Warnings::default();
        warnings.not_locked("a".into(), "Studio".into());
        warnings.monitors("a".into(), "The monitors of A.".into());
        warnings.monitors("b".into(), "The monitors of B.".into());
        warnings.forget("a");
        assert_eq!(told(&warnings), "The monitors of B.");
    }

    /// Two different things, and each start window is closed without closing what it tells.
    #[test]
    fn each_start_window_first_tells_what_none_has_shown() {
        let mut warnings = Warnings::default();
        warnings.monitors("b".into(), "The monitors of B.".into());
        warnings.not_locked("a".into(), "Studio".into());
        warnings.monitors("c".into(), "The monitors of C.".into());
        for expected in ["Studio may not", "The monitors of B.", "The monitors of C."] {
            assert!(warnings.is_unheard());
            for _ in 0..3 {
                // Drawing it does not change what is told.
                assert!(told(&warnings).starts_with(expected), "{expected}");
                warnings.heard();
            }
            warnings.start_closed();
        }
        // All is still there, in the usual order, and nothing needs another window.
        for expected in ["Studio may not", "The monitors of B.", "The monitors of C."] {
            assert!(!warnings.is_unheard());
            assert!(told(&warnings).starts_with(expected), "{expected}");
            warnings.heard();
            warnings.close();
        }
        assert!(warnings.says().is_none());

        // A new one about a lock is told together with the one from before.
        warnings.not_locked("a".into(), "Studio".into());
        warnings.heard();
        warnings.start_closed();
        warnings.not_locked("b".into(), "Office".into());
        assert!(told(&warnings).starts_with("Studio and Office may not"));
    }

    #[test]
    fn what_could_not_be_shown_is_not_read() {
        let mut warnings = Warnings::default();
        warnings.monitors("b".into(), "The monitors of B.".into());
        warnings.not_locked("a".into(), "Studio".into());
        let (texts, numbers) = warnings.unshown();
        assert!(texts[0].starts_with("Studio may not") && texts[1] == "The monitors of B.");
        warnings.could_not_show(&numbers);
        assert!(!warnings.is_unheard() && !warnings.is_unlocked_unheard());
        assert_eq!(warnings.unshown(), (texts, numbers.clone()));
        assert!(told(&warnings).starts_with("Studio may not"));

        // The same again is another warning, which reading the first does not answer.
        warnings.not_locked("a".into(), "Studio".into());
        assert!(warnings.is_unheard() && warnings.is_unlocked_unheard());
        warnings.read(&numbers);
        assert_eq!(warnings.unshown().0.len(), 1);
        assert!(told(&warnings).starts_with("Studio may not"));

        // What a start window has shown needs no message box.
        warnings.heard();
        assert_eq!(warnings.unshown(), (Vec::new(), Vec::new()));
    }
}
