### Changed

- **`flui-engine`**: a phone's log names the GPU backend that answered, the ones that did not and
  why, each GPU error and the loss of the device. It read `<private>` for all of them, which left a
  refused shader on a device with no cause to look for.
