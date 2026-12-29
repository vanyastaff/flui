### Fixed

- **`flui-widgets`**: an `Outlet` moved by its `GlobalKey` out of every shell and back shows the pages of its run once each. The pages it had before it left stayed mounted under the new ones, one more set at each return.
