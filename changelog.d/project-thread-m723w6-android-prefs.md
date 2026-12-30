### Fixed

- **System preferences on Android** are read one by one: a setting that cannot be read, or a gesture timeout
  Android reports as negative, keeps the value it had and is asked for again, and the others follow the
  system. One of them failing kept every change from the application.
- **A system preference that cannot be read on Windows or Android** is named in a warning, and a read that
  tells no value at all is an error instead of an empty answer.
