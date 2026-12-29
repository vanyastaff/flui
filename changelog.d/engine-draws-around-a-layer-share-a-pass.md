### Changed

- **`flui-engine`**: what is drawn before, under and after a layer with an opacity goes in one render pass, with the layer
  between, where each stretch took a pass of its own. So do the draws around a group that fades without a target.
