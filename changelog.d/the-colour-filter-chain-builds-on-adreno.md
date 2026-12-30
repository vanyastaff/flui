### Fixed

- **`flui-engine`**: an application crashed about a second after its start on phones whose Adreno driver cannot compile
  the shader of a chain of colour filters (seen on a Galaxy S21 with Android 15). The shader no longer copies a whole
  stage of the chain.
