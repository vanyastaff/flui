### Changed

- **Breaking:** `Router::new(floor, page)` opens with the pages below `floor` that its path derives (`Routable::back_stack`), as a link to the same path does, so Back reaches them. A route whose path does not parse back to it opens alone. To keep a page off the stack, such as a home behind a sign-in, give the Router a `guard` that redirects it to the sign-in, which then opens alone.
