use std::fmt;
use std::hash::{Hash, Hasher};
use std::marker::PhantomData;

/// An integer code the enum `T` has no name for in this version of the crate.
///
/// It is the payload of the `Unknown` variant of `T`. A value comes only from
/// parsing or from `T::from(i32)`, and neither produces one for a code `T`
/// knows. The type parameter keeps a value taken from one enum out of another,
/// where the same code may have a name.
///
/// ```
/// use google_play_billing::rtdn::OneTimeProductNotificationType;
///
/// let kind = OneTimeProductNotificationType::from(4);
/// let OneTimeProductNotificationType::Unknown(code) = kind else {
///     unreachable!("one-time products have no code 4")
/// };
/// assert_eq!(code.get(), 4);
/// assert_eq!(OneTimeProductNotificationType::Unknown(code), kind);
/// ```
///
/// Code 4 has a name for subscriptions, so the same value is refused there:
///
/// ```compile_fail,E0308
/// use google_play_billing::rtdn::{OneTimeProductNotificationType, SubscriptionNotificationType};
///
/// let OneTimeProductNotificationType::Unknown(code) = OneTimeProductNotificationType::from(4) else {
///     unreachable!("one-time products have no code 4")
/// };
/// let purchased_in_disguise = SubscriptionNotificationType::Unknown(code);
/// ```
pub struct UnknownCode<T> {
    code: i32,
    owner: PhantomData<fn() -> T>,
}

impl<T> UnknownCode<T> {
    pub(crate) const fn new(code: i32) -> Self {
        Self {
            code,
            owner: PhantomData,
        }
    }

    /// The integer code as Google Play sent it.
    pub const fn get(self) -> i32 {
        self.code
    }
}

// Implemented by hand because a derive would require the same traits of `T`,
// which is only a marker here.
impl<T> Clone for UnknownCode<T> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<T> Copy for UnknownCode<T> {}

impl<T> PartialEq for UnknownCode<T> {
    fn eq(&self, other: &Self) -> bool {
        self.code == other.code
    }
}

impl<T> Eq for UnknownCode<T> {}

impl<T> Hash for UnknownCode<T> {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.code.hash(state);
    }
}

impl<T> fmt::Debug for UnknownCode<T> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_tuple("UnknownCode")
            .field(&self.code)
            .finish()
    }
}

impl<T> fmt::Display for UnknownCode<T> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.code.fmt(formatter)
    }
}

/// A string value the enum `T` has no name for in this version of the crate.
///
/// It is the payload of the `Unknown` variant of the enums that mirror
/// Google's string constants. A value comes only from parsing or from
/// `T::from(&str)`, and neither produces one for a value `T` knows. As with
/// [`UnknownCode`], the type parameter ties it to one enum.
pub struct UnknownValue<T> {
    value: Box<str>,
    owner: PhantomData<fn() -> T>,
}

impl<T> UnknownValue<T> {
    pub(crate) fn new(value: &str) -> Self {
        Self {
            value: value.into(),
            owner: PhantomData,
        }
    }

    /// The value as Google Play sent it.
    pub fn as_str(&self) -> &str {
        &self.value
    }
}

impl<T> Clone for UnknownValue<T> {
    fn clone(&self) -> Self {
        Self {
            value: self.value.clone(),
            owner: PhantomData,
        }
    }
}

impl<T> PartialEq for UnknownValue<T> {
    fn eq(&self, other: &Self) -> bool {
        self.value == other.value
    }
}

impl<T> Eq for UnknownValue<T> {}

impl<T> Hash for UnknownValue<T> {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.value.hash(state);
    }
}

impl<T> fmt::Debug for UnknownValue<T> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_tuple("UnknownValue")
            .field(&self.value)
            .finish()
    }
}

impl<T> fmt::Display for UnknownValue<T> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.value)
    }
}
