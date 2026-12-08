### Fixed

- An Android display on API 35 reports its colour again: the HDR headroom (`Display.getHighestHdrSdrRatio`) is read from API 36, where Android added it, instead of 35, where the missing method failed the display's whole colour report.
