### Fixed

- On X11 a copied text can be pasted after its application is gone, whatever its length: GNOME's and
  Cinnamon's clipboard managers ask for it in one `MULTIPLE` request, which was refused, a text longer
  than 256 KiB was not handed over, and a copy made as the application exits was dropped. A manager
  has a second for each step of its reading and five in all, and one that does not answer no longer
  takes the time in which other applications are told that their request is refused.

### Added

- The X11 clipboard and primary selection answer `MULTIPLE`, several targets in one request, and the
  clipboard's `TARGETS` lists `MULTIPLE` and `SAVE_TARGETS`.
