### Changed

- Material's `InkWell` shows Flutter's default cursor, `adaptiveClickable`, while it can be pressed: the arrow on native platforms over whatever cursor lies behind the well, and the pointing hand on the web. `CupertinoButton` shows the pointing hand on the web while it can be pressed. A control that cannot be pressed leaves the cursor to what lies behind it.
