//! The atomics two threads meet at.
//!
//! They are `std`'s. With the `testing` feature each is `std`'s behind a step
//! of `testing::schedules`, so an explored run can let another thread go on
//! before every operation; those are the operations the workspace uses, and a
//! new one is added here first.

#[cfg(not(feature = "testing"))]
pub use std::sync::atomic::{AtomicBool, AtomicU8, AtomicUsize, Ordering};

#[cfg(feature = "testing")]
pub use stepped::{AtomicBool, AtomicU8, AtomicUsize, Ordering};

#[cfg(feature = "testing")]
mod stepped {
    pub use std::sync::atomic::Ordering;

    use super::super::turns;

    macro_rules! stepped {
        ($name:ident, $value:ty, $($method:ident)*) => {
            #[doc = concat!("`std`'s `", stringify!($name), "`, each of whose operations is a step of an explored run.")]
            #[derive(Debug, Default)]
            #[repr(transparent)]
            pub struct $name(std::sync::atomic::$name);

            impl $name {
                /// An atomic holding `value`.
                #[must_use]
                pub const fn new(value: $value) -> Self {
                    Self(std::sync::atomic::$name::new(value))
                }

                /// The value now.
                #[must_use]
                pub fn load(&self, order: Ordering) -> $value {
                    turns::step();
                    self.0.load(order)
                }

                /// Put `value` in place of what is held.
                pub fn store(&self, value: $value, order: Ordering) {
                    turns::step();
                    self.0.store(value, order);
                }

                /// Put `new` in place of `current` where that is held; what was held.
                ///
                /// # Errors
                /// What is held in place of `current`.
                pub fn compare_exchange(
                    &self,
                    current: $value,
                    new: $value,
                    success: Ordering,
                    failure: Ordering,
                ) -> Result<$value, $value> {
                    turns::step();
                    self.0.compare_exchange(current, new, success, failure)
                }

                $(
                    #[doc = concat!("As `std`'s `", stringify!($method), "`: what was held before.")]
                    pub fn $method(&self, value: $value, order: Ordering) -> $value {
                        turns::step();
                        self.0.$method(value, order)
                    }
                )*
            }
        };
    }

    stepped!(AtomicBool, bool, swap);
    stepped!(AtomicU8, u8, swap fetch_max);
    stepped!(AtomicUsize, usize, swap fetch_add fetch_sub);
}
