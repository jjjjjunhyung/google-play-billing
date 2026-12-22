//! `Debug` output that leaves out tokens and personal data.

use std::collections::HashMap;
use std::fmt;

/// Writes `Debug` for a struct with members that must not end up in a log: a
/// token, or what tells who the user is.
///
/// The members are listed as they are declared, each one to conceal with what
/// stands in for it. The list has to name every member, so one added to the
/// struct does not compile until it is decided whether it may be shown.
macro_rules! debug_concealing {
    ($name:ident { $($field:ident $(=> $stand_in:literal)?),+ $(,)? }) => {
        impl std::fmt::Debug for $name {
            fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                let Self { $($field),+ } = self;
                formatter
                    .debug_struct(stringify!($name))
                    $(.field(
                        stringify!($field),
                        $crate::conceal::debug_concealing!(@value $field $(=> $stand_in)?),
                    ))+
                    .finish()
            }
        }
    };
    (@value $field:ident) => { $field };
    (@value $field:ident => $stand_in:literal) => {
        &$crate::conceal::Concealed($field, $stand_in)
    };
}
pub(crate) use debug_concealing;

/// A text, shown as what stands in for it. Whether there is one, and whether
/// it is empty, still shows.
pub(crate) struct Concealed<'a, T>(pub(crate) &'a T, pub(crate) &'static str);

impl fmt::Debug for Concealed<'_, String> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(if self.0.is_empty() { "\"\"" } else { self.1 })
    }
}

impl fmt::Debug for Concealed<'_, Option<String>> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let text = self.0.as_ref().map(|text| Concealed(text, self.1));
        fmt::Debug::fmt(&text, formatter)
    }
}

/// Shows the names.
impl fmt::Debug for Concealed<'_, HashMap<String, String>> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let entries = self.0.iter();
        formatter
            .debug_map()
            .entries(entries.map(|(name, value)| (name, Concealed(value, self.1))))
            .finish()
    }
}
