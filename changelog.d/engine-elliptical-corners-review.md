### Fixed

- `FragmentProgram::try_new` refuses a program whose source uses an identifier the host's SDF
  prelude declares (`ellipticalCorner`, `concentricBand`, `RECT_FLAG_ALIASED` and the rest), as
  it refuses the prelude's other names; a program that declared one before compiled and then
  failed at its first draw.
