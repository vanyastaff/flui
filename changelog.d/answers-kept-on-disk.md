### Added

- An answer of a server may be kept on the disk and answer the next request, also at the next start and without a network: `HttpRequest::keep(Keep::ByTheServer)` by what the server says (RFC 9111), `Keep::OldFirst` with an old answer at once and the new one fetched behind it. `Image::network` asks for the latter; `ImageSource::keep` and `NetworkImage::keep` say otherwise for one picture. `AppConfig::kept_answers_limit` bounds the disk they take, 256 MiB unless said, and `Http::forget_kept` removes them (ADR-0610).

### Changed

- **Breaking:** an `HttpClient` says how it forgets what it keeps: `HttpClient::forget_kept`.
