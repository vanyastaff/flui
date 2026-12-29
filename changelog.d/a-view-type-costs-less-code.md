### Changed

- **Each view type costs an application about 1.2 KB less code.** The steps around an author's
  `build`, `provide`, `create_state`, `apply_view`, `create_render_object` and
  `did_unmount_render_object` are compiled once instead of once per view type; the generated
  counter's element code falls by 21%.
