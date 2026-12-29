//! Decides whether typing into the focused field is safe.

use voxrilo_core::session::InsertOutcome;

#[derive(Debug, Clone, Copy)]
pub struct Focus<'a> {
    pub id: &'a [i32],
    pub is_password: bool,
    pub takes_text: bool,
}

/// What is known about the field, at the moment of typing.
#[derive(Debug, Clone, Copy)]
pub struct Situation<'a> {
    /// Same window and control as when dictation began. Always true when the
    /// user explicitly asked to insert into the current field.
    pub same_window: bool,
    pub elevated: bool,
    /// Id of the text field at the start; `None` if there was none, or if it is
    /// unknown or irrelevant.
    pub started_in: Option<&'a [i32]>,
    /// `None` if the app did not answer.
    pub now: Option<Focus<'a>>,
    pub allow_unverified: bool,
}

/// `Inserted` means that typing may go ahead.
pub fn verdict(s: Situation<'_>) -> InsertOutcome {
    if !s.same_window {
        return InsertOutcome::TargetChanged;
    }
    if s.elevated {
        return InsertOutcome::Elevated;
    }
    let Some(now) = s.now else {
        return if s.allow_unverified {
            InsertOutcome::Inserted
        } else {
            InsertOutcome::Unverified
        };
    };
    if now.is_password {
        return InsertOutcome::SecureField;
    }
    match s.started_in {
        // An empty id means that the app does not identify its elements.
        Some(before) if !before.is_empty() && !now.id.is_empty() && before != now.id => {
            InsertOutcome::TargetChanged
        }
        _ if !now.takes_text => InsertOutcome::NoTextField,
        _ => InsertOutcome::Inserted,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FIELD: Focus<'_> = Focus {
        id: &[42, 1],
        is_password: false,
        takes_text: true,
    };
    const OK: Situation<'_> = Situation {
        same_window: true,
        elevated: false,
        started_in: Some(&[42, 1]),
        now: Some(FIELD),
        allow_unverified: false,
    };

    #[test]
    fn unchanged_field_may_be_typed_into() {
        assert_eq!(verdict(OK), InsertOutcome::Inserted);
    }

    #[test]
    fn another_window_or_field_is_never_typed_into() {
        assert_eq!(
            verdict(Situation {
                same_window: false,
                ..OK
            }),
            InsertOutcome::TargetChanged
        );
        let moved = Situation {
            now: Some(Focus {
                id: &[42, 2],
                ..FIELD
            }),
            ..OK
        };
        assert_eq!(verdict(moved), InsertOutcome::TargetChanged);
    }

    #[test]
    fn password_fields_are_refused_even_when_unverified_typing_is_allowed() {
        let s = Situation {
            now: Some(Focus {
                is_password: true,
                ..FIELD
            }),
            allow_unverified: true,
            ..OK
        };
        assert_eq!(verdict(s), InsertOutcome::SecureField);
    }

    #[test]
    fn text_is_never_typed_where_it_would_vanish() {
        let button = Focus {
            takes_text: false,
            ..FIELD
        };
        for started_in in [None, Some(FIELD.id)] {
            let s = Situation {
                started_in,
                now: Some(button),
                allow_unverified: true,
                ..OK
            };
            assert_eq!(verdict(s), InsertOutcome::NoTextField);
        }
    }

    #[test]
    fn unanswered_check_follows_the_setting() {
        let s = Situation { now: None, ..OK };
        assert_eq!(verdict(s), InsertOutcome::Unverified);
        assert_eq!(
            verdict(Situation {
                allow_unverified: true,
                ..s
            }),
            InsertOutcome::Inserted
        );
    }

    #[test]
    fn apps_without_element_ids_rely_on_the_window() {
        assert_eq!(
            verdict(Situation {
                started_in: Some(&[]),
                ..OK
            }),
            InsertOutcome::Inserted
        );
        assert_eq!(
            verdict(Situation {
                started_in: None,
                ..OK
            }),
            InsertOutcome::Inserted
        );
    }

    #[test]
    fn elevated_apps_are_reported_as_such() {
        assert_eq!(
            verdict(Situation {
                elevated: true,
                ..OK
            }),
            InsertOutcome::Elevated
        );
    }
}
