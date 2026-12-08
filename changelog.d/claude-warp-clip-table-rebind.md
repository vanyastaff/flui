### Fixed

- On D3D12, a clipped rect or circle drawn after a run of text no longer reads the glyph atlas's descriptor table as its clip table: the clipped shape layout binds an empty group 1, so wgpu rebinds the clip table after the text's layout. Microsoft WARP removed the device on such a frame.
