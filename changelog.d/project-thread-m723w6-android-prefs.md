### Fixed

- **System preferences on Android** are read one by one: a setting that cannot be read, or a gesture timeout
  Android reports as negative, keeps the value it had and is asked for again, and the others follow the
  system. One of them failing kept every change from the application.
