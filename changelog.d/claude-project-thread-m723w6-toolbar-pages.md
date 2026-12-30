### Added

- flui-widgets: `ToolbarPages`, a toolbar's commands in pages of one row with a back and a next button between them, the form iOS gives a toolbar too narrow for its commands (`ToolbarItems` keeps one row and shows the rest in a column). A design package draws the page buttons with `page_button`, whose look is given the states of its button, and the toolbar gives every look the buttons' role, labels and tap; `divider` draws a line between each two shown neighbours.
- flui-objects: `RenderToolbarPages` lays those pages out, reports the page shown and the page count to a `ToolbarPagesReport`, and mirrors its page in a right-to-left toolbar.
