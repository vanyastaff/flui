### Added

- `flui_rendering::parent_data::ParentData::inspect`, a provided method: a parent data type
  writes what the view that configures the child set, as fields named `parent.<name>`, and
  nothing a view left unset. Flex, stack, custom multi-child layout, table cell and cross-axis
  sliver group parent data write theirs. A render node's description adds them after its object's own
  fields, so the `Configuration` record of a frame capture holds them, and a child given
  another flex factor is blamed on the configuration, not on the layout (ADR-0406 §1).

### Removed

- `PipelineOwner::seed_parent_data` (feature `testing`): the render-object harness installs a
  `ParentDataSeed` on its node at mount through `PipelineOwner::update_parent_data`, as a view
  writes parent data.
