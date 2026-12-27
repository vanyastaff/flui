### Fixed

- **`flui-interaction`**: a double tap whose second press stopped moving content, or was taken by
  another gesture as it came, is heard again on later presses. The recognizer waited for the
  refused press for good and took no other.
