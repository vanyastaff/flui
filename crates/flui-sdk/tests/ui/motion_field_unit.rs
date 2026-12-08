use flui_sdk::animation::MotionValue;
use flui_sdk::painting::styling::Color;

#[derive(Clone, MotionValue)]
struct Unmarked {
    width: f64,
}

#[derive(Clone, MotionValue)]
struct UnknownKey {
    #[motion(angle)]
    turn: f64,
}

#[derive(Clone, MotionValue)]
struct NotAnF64 {
    #[motion(length)]
    tint: Color,
}

#[derive(Clone, MotionValue)]
struct BothKeys(#[motion(length, fraction)] f64);

fn main() {}
