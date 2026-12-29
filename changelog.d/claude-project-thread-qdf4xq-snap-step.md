### Added

- `SnapPolicy::step`: under a policy that answers it, one notch of a mouse wheel, one arrow key and one assistive step move a scrollable by one target, whatever distance the host reports. A high-resolution wheel steps once per whole detent, and a stream of pixels settles on a target 150 ms after its last packet. The method is provided: every other policy scrolls as before (ADR-0544 §4).
- `SnapPolicy::travel` and `SnapTravel`: a policy may let a fling coast to its target on friction instead of springing to it.
