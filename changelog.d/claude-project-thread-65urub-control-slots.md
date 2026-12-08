### Changed

- Material's `InkWell` shows Flutter's default cursor, `adaptiveClickable`: the arrow over the well on native platforms whatever cursor the content beneath asks for, and the pointing hand on the web while the well can be pressed. `CupertinoButton` shows the pointing hand on the web while it can be pressed and leaves the cursor to what lies beneath elsewhere.
