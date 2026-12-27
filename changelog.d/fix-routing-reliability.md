### Fixed

- **`flui-view`**: `OpenedUrl::parse` rejects malformed authorities such as invalid userinfo or a port without a host (`http://:8080/x`).
