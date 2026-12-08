### Fixed

- **`flui-protocol`**: `Greeting`, `Request` and `Unread` read a line only from a JSON object. A
  line written as an array of a request's fields was read as that request, and the agent's
  refusal of a broken line answered an id an array held. Such a line is now refused as one that
  names no request.
