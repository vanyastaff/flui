### Changed

- **`flui-rendering`**: while a screen reader or an agent reads a window, a label that changes in a long
  page costs its own row and not the page: the rows its layout left where they were are not looked at
  again. In a page of 2 000 rows such a frame takes half the instructions it took
  ([ADR-0483](/docs/adr/ADR-0483-an-unchanged-subtree-keeps-its-semantics-nodes-and-a-move-is-its-containers-transform.md)).
