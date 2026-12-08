### Changed

- An `Announcer` keeps at most `Announcer::MAX_PENDING` messages of one urgency waiting for a frame and drops the oldest past it; a message longer than `Announcer::MAX_MESSAGE_BYTES` is refused with `AnnounceError::MessageTooLong`.
