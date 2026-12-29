//! An HTTP client's authority: equal for every handle over one client's
//! state, and never equal to another's, a dead one included.

use std::sync::Arc;

use flui_platform::http::HttpAuthority;

/// Handles over one state share its authority; two states never do, and an
/// authority whose state is gone matches none of the states allocated after
/// it, even where the allocator would reuse its address.
///
/// Red-check: compare authorities by `Weak::upgrade`.
/// ```diff
/// src/http.rs
/// -        std::ptr::addr_eq(self.0.as_ptr(), other.0.as_ptr())
/// +        self.0.upgrade().map(|s| Arc::as_ptr(&s).cast::<()>()) == other.0.upgrade().map(|s| Arc::as_ptr(&s).cast::<()>())
/// ```
/// Red-check: compare by an address no weak reference holds.
/// ```diff
/// src/http.rs
/// -pub struct HttpAuthority(Weak<dyn Any + Send + Sync>);
/// +pub struct HttpAuthority(usize);
/// @@
/// -        let state: Weak<T> = Arc::downgrade(state);
/// -        Self(state)
/// +        Self(Arc::as_ptr(state).cast::<()>() as usize)
/// @@
/// -        std::ptr::addr_eq(self.0.as_ptr(), other.0.as_ptr())
/// +        self.0 == other.0
/// @@
/// -        self.0.as_ptr().cast::<()>().hash(state);
/// +        self.0.hash(state);
/// @@
/// -            .field(&self.0.as_ptr().cast::<()>())
/// +            .field(&self.0)
/// ```
#[test]
fn an_authority_is_its_states_allocation_and_outlives_it() {
    let pool = Arc::new(7_u64);
    assert_eq!(
        HttpAuthority::of(&pool),
        HttpAuthority::of(&Arc::clone(&pool))
    );
    assert_ne!(
        HttpAuthority::of(&pool),
        HttpAuthority::of(&Arc::new(7_u64))
    );

    let dead = HttpAuthority::of(&pool);
    drop(pool);
    assert_eq!(dead, dead.clone(), "a dead authority is still itself");
    let other = HttpAuthority::of(&Arc::new(7_u64));
    assert_ne!(dead, other, "two pools that are gone are still two");
    for _ in 0..1024 {
        let fresh = Arc::new(7_u64);
        assert_ne!(
            dead,
            HttpAuthority::of(&fresh),
            "a dropped pool's authority never matches a later one"
        );
    }
}
