### Changed

- **`flui-native`**: `UrlSessionClient`, `UrlConnectionClient`, `WinHttpClient` and `KeptAnswers` are
  built under the `http` feature, as `UreqClient` is, so an application without it takes none of
  their code or packages: five packages fewer on Windows and on Android.

### Fixed

- **`flui-native`**: macOS, iOS, Android and Windows build without the `http` feature again.
