### Removed

- `ElementBase::current_key_hash`: an element answers its key with
  `ElementBase::current_key` alone, and the reconciler hashes that key, so an
  element can no longer report a hash that disagrees with the key it exposes.
