### Fixed

- **`flui-interaction`**: a contact ended by the binding itself (focus loss, a withdrawn surface, a lost capture) and a move the frame held back name their own contact to the gesture arena, not the input that happened to be in dispatch. The hold on hover that a drag took ends with the drag's contact and on a pause, so the next press no longer finds hover frozen.
