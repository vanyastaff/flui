### Changed

- `flui-engine`: raise `DrawBatcher`'s `PathCache` entry cap from 512 to 4096 (keeping initial capacity capped at 512 slots and total bytes governed by `MemoryLedger`), eliminating per-frame cache thrashing on dense path scenes.
