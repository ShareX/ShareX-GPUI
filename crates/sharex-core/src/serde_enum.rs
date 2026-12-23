//! Enums serialized the way ShareX's Newtonsoft.Json `StringEnumConverter` writes them: by name, with
//! `[Flags]` enums as comma separated names. Reading is lenient like ShareX's settings loader: numbers are
//! accepted, and a name this version does not know reads as the enum's first value here. The settings loader
//! (`settings::parse_value`) then gives such a member its own default, as `SettingsBase` does: it notes the unknown
//! names while it reads ([`recording`]), and finds the members that hold them by reading again with them refused
//! ([`strict`]).

use std::cell::RefCell;

/// What an unknown name does while this thread reads.
enum Mode {
    /// Reads as the first value, unnoted.
    Lenient,
    /// Reads as the first value, and the name is noted.
    Record(Vec<String>),
    /// Fails the read, like Json.NET's `Error converting value`.
    Strict,
}

thread_local! {
    static MODE: RefCell<Mode> = const { RefCell::new(Mode::Lenient) };
}

/// Runs `f` with `mode`, putting the previous mode back afterwards (also when `f` panics).
fn with_mode<R>(mode: Mode, f: impl FnOnce() -> R) -> (R, Mode) {
    struct Restore(Option<Mode>);
    impl Drop for Restore {
        fn drop(&mut self) {
            if let Some(previous) = self.0.take() {
                MODE.with(|m| *m.borrow_mut() = previous);
            }
        }
    }
    let previous = MODE.with(|m| std::mem::replace(&mut *m.borrow_mut(), mode));
    let mut restore = Restore(Some(previous));
    let result = f();
    let previous = restore.0.take().expect("set above");
    let ended = MODE.with(|m| std::mem::replace(&mut *m.borrow_mut(), previous));
    (result, ended)
}

/// Runs `f` and returns, with its result, the unknown enum names read meanwhile on this thread, each once.
pub fn recording<R>(f: impl FnOnce() -> R) -> (R, Vec<String>) {
    let (result, ended) = with_mode(Mode::Record(Vec::new()), f);
    let names = match ended {
        Mode::Record(names) => names,
        _ => Vec::new(),
    };
    (result, names)
}

/// Runs `f` with unknown enum names failing the read.
pub fn strict<R>(f: impl FnOnce() -> R) -> R {
    with_mode(Mode::Strict, f).0
}

/// Called by the enums' `Deserialize` with a name they do not know: notes it when recording, and says whether the
/// read must fail.
#[doc(hidden)]
pub fn unknown_name(name: &str) -> bool {
    MODE.with(|m| match &mut *m.borrow_mut() {
        Mode::Lenient => false,
        Mode::Record(names) => {
            if !names.iter().any(|n| n == name) {
                names.push(name.to_string());
            }
            false
        }
        Mode::Strict => true,
    })
}

/// The error of a name read in [`strict`] mode, worded as Json.NET's.
#[doc(hidden)]
pub fn unknown_name_error<E: serde::de::Error>(name: &str, type_name: &str) -> E {
    E::custom(format!("Error converting value {name:?} to type '{type_name}'"))
}

/// Defines an enum written by name. The first variant is the default (C#'s `default(T)`).
#[macro_export]
macro_rules! named_enum {
    (
        $(#[$meta:meta])*
        $vis:vis enum $name:ident { $($(#[$vmeta:meta])* $variant:ident),* $(,)? }
    ) => {
        $(#[$meta])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
        $vis enum $name { $($(#[$vmeta])* $variant),* }

        impl Default for $name {
            fn default() -> Self {
                Self::ALL[0]
            }
        }

        impl $name {
            pub const ALL: &'static [$name] = &[$($name::$variant),*];

            pub fn name(self) -> &'static str {
                match self { $($name::$variant => stringify!($variant)),* }
            }

            pub fn from_name(s: &str) -> Option<Self> {
                let s = s.trim();
                Self::ALL.iter().copied().find(|v| v.name().eq_ignore_ascii_case(s))
            }

            pub fn index(self) -> usize {
                Self::ALL.iter().position(|v| *v == self).unwrap_or(0)
            }
        }

        impl serde::Serialize for $name {
            fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
                s.serialize_str(self.name())
            }
        }

        impl<'de> serde::Deserialize<'de> for $name {
            fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
                let v = serde_json::Value::deserialize(d)?;
                Ok(match v {
                    serde_json::Value::String(s) => match Self::from_name(&s) {
                        Some(v) => v,
                        // A number in a string reads as the number does (`StringEnumConverter` allows integers).
                        None if let Ok(i) = s.trim().parse::<u64>() => Self::ALL.get(i as usize).copied().unwrap_or_default(),
                        None if $crate::serde_enum::unknown_name(&s) => {
                            return Err($crate::serde_enum::unknown_name_error(&s, stringify!($name)));
                        }
                        None => Self::default(),
                    },
                    serde_json::Value::Number(n) => n.as_u64().and_then(|i| Self::ALL.get(i as usize).copied()).unwrap_or_default(),
                    _ => Self::default(),
                })
            }
        }
    };
}

/// Defines a `[Flags]` enum: `None` is 0 and each flag is a bit. Written as `"A, B"` in ascending bit order.
#[macro_export]
macro_rules! flags_enum {
    (
        $(#[$meta:meta])*
        $vis:vis struct $name:ident { $($flag:ident = $bit:expr),* $(,)? }
    ) => {
        $(#[$meta])*
        #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
        $vis struct $name(pub u64);

        #[allow(non_upper_case_globals)]
        impl $name {
            pub const None: $name = $name(0);
            $(pub const $flag: $name = $name(1u64 << $bit);)*
            /// The flags with their names, in bit order.
            pub const ALL: &'static [($name, &'static str)] = &[$(($name(1u64 << $bit), stringify!($flag))),*];

            pub fn contains(self, other: $name) -> bool {
                other.0 != 0 && self.0 & other.0 == other.0
            }

            pub fn is_empty(self) -> bool {
                self.0 == 0
            }

            pub fn set(&mut self, other: $name, on: bool) {
                if on { self.0 |= other.0 } else { self.0 &= !other.0 }
            }

            /// Toggles `other` (`EnumExtensions.Swap`).
            pub fn toggle(&mut self, other: $name) {
                self.0 ^= other.0;
            }

            pub fn name_of(flag: $name) -> &'static str {
                Self::ALL.iter().find(|(f, _)| *f == flag).map(|(_, n)| *n).unwrap_or("None")
            }

            pub fn to_names(self) -> String {
                if self.0 == 0 {
                    return "None".to_string();
                }
                Self::ALL.iter().filter(|(f, _)| self.contains(*f)).map(|(_, n)| *n).collect::<Vec<_>>().join(", ")
            }

            pub fn from_names(s: &str) -> Self {
                let mut out = $name(0);
                for part in s.split(',') {
                    let part = part.trim();
                    if let Some((f, _)) = Self::ALL.iter().find(|(_, n)| n.eq_ignore_ascii_case(part)) {
                        out.0 |= f.0;
                    } else if let Ok(n) = part.parse::<u64>() {
                        out.0 |= n;
                    }
                }
                out
            }
        }

        impl std::ops::BitOr for $name {
            type Output = $name;
            fn bitor(self, rhs: $name) -> $name {
                $name(self.0 | rhs.0)
            }
        }

        impl std::ops::BitOrAssign for $name {
            fn bitor_assign(&mut self, rhs: $name) {
                self.0 |= rhs.0;
            }
        }

        impl serde::Serialize for $name {
            fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
                s.serialize_str(&self.to_names())
            }
        }

        impl<'de> serde::Deserialize<'de> for $name {
            fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
                let v = serde_json::Value::deserialize(d)?;
                Ok(match v {
                    serde_json::Value::String(s) => {
                        let known = s.split(',').map(str::trim).all(|part| {
                            part.is_empty() || part.eq_ignore_ascii_case("None") || part.parse::<u64>().is_ok() || Self::ALL.iter().any(|(_, n)| n.eq_ignore_ascii_case(part))
                        });
                        if !known && $crate::serde_enum::unknown_name(&s) {
                            return Err($crate::serde_enum::unknown_name_error(&s, stringify!($name)));
                        }
                        Self::from_names(&s)
                    }
                    serde_json::Value::Number(n) => $name(n.as_u64().unwrap_or(0)),
                    _ => $name(0),
                })
            }
        }
    };
}

#[cfg(test)]
#[allow(dead_code)]
mod tests {
    use super::{recording, strict};

    crate::named_enum! {
        enum Shape { Square, Circle }
    }

    crate::flags_enum! {
        struct Marks { Dot = 0, Line = 1 }
    }

    #[test]
    fn unknown_names_are_noted_while_recording_and_refused_when_strict() {
        let read = |s: &str| serde_json::from_value::<Shape>(serde_json::json!(s));
        let flags = |s: &str| serde_json::from_value::<Marks>(serde_json::json!(s));
        assert_eq!(read("Hexagon").unwrap(), Shape::Square, "lenient outside the settings loader");
        assert_eq!(flags("Dot, Arrow").unwrap(), Marks::Dot);

        let (results, names) = recording(|| (read("Hexagon").unwrap(), read("circle").unwrap(), read("Hexagon").unwrap(), flags("Dot, Arrow").unwrap(), flags("None").unwrap(), flags("Line, 1, ").unwrap()));
        assert_eq!(results, (Shape::Square, Shape::Circle, Shape::Square, Marks::Dot, Marks::None, Marks::Line | Marks::Dot));
        assert_eq!(names, ["Hexagon", "Dot, Arrow"]);

        let error = strict(|| read("Hexagon")).unwrap_err().to_string();
        assert!(error.contains("Error converting value \"Hexagon\""), "{error}");
        assert!(strict(|| flags("Dot, Arrow")).is_err());
        assert_eq!(strict(|| read(" Circle ")).unwrap(), Shape::Circle);
        // A number in a string is no unknown name.
        assert_eq!(strict(|| read("1")).unwrap(), Shape::Circle);
        // The mode ends with the call, nested ones too.
        let ((), names) = recording(|| strict(|| assert!(read("Hexagon").is_err())));
        assert!(names.is_empty());
        assert_eq!(read("Hexagon").unwrap(), Shape::Square);
    }
}
