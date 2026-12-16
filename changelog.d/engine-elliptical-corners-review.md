### Fixed

- `FragmentProgram::try_new` refuses a program that declares a name the host's SDF prelude
  declares (`ellipticalCorner`, `concentricBand`, `RECT_FLAG_ALIASED` and the rest), which
  before compiled and then failed at its first draw.
