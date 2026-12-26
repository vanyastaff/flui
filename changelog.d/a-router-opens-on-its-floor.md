### Changed

- **Breaking:** `Router::new(floor, page)` opens with the pages below `floor` that its path derives (`Routable::back_stack`), as a link to the same path does, so Back reaches them. A route whose path does not parse back to it opens alone. For a page that must open alone, such as a sign-in page, restore it alone: `Router::new(login, page).restore(Restore::new(vec![login]))`; a link that launches the application still opens the page it names.
