//! Arithmetic with a logical f64 and a device coordinate does not compile.

fn main() {
    use flui_foundation::geometry::DeviceCoord;

    let _ = 10.0_f64 + DeviceCoord::from_raw(5.0);
}
