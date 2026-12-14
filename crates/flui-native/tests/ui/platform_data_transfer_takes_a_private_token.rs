//! A dyn Platform does not answer data_transfer: its token cannot be built outside the crate.

fn main() {
    fn transfer(platform: &dyn flui_native::Platform) {
        let _ = platform.data_transfer(Default::default());
    }
}
