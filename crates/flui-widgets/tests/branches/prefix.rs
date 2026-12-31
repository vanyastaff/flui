//! A prefix parameter whose `==` takes for equal two values it prints apart.

use flui_widgets::ParkedRun;

use super::*;

/// The name of a team, compared without its case.
#[derive(Debug, Clone)]
struct Team(String);

impl PartialEq for Team {
    fn eq(&self, other: &Self) -> bool {
        self.0.eq_ignore_ascii_case(&other.0)
    }
}

impl Eq for Team {}

impl FromStr for Team {
    type Err = std::convert::Infallible;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        Ok(Self(text.to_owned()))
    }
}

impl fmt::Display for Team {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

#[derive(Routable, Debug, Clone, PartialEq)]
enum TeamsRoute {
    #[nest("/team/:team", branches)]
    Of { team: Team, route: Nested<TeamTab> },
}

#[derive(Routable, Debug, Clone, PartialEq)]
enum TeamTab {
    #[nest("/")]
    Board(Nested<ListRoute>),
    #[nest("/files")]
    Files(Nested<ListRoute>),
}

#[derive(Routable, Debug, Clone, PartialEq)]
enum ListRoute {
    #[route("/")]
    All {
        #[query]
        sort: String,
    },
}

fn team(location: &str) -> TeamsRoute {
    TeamsRoute::parse(location).expect("a location of the application")
}

/// A prefix written another way is the prefix it equals: a `go` to it keeps the
/// shell with its parked tab, and the stack opens again as it was saved.
#[test]
fn a_prefix_that_is_equal_but_printed_otherwise_continues_its_run() {
    for location in ["/team/Core/files?sort=b", "/team/core/files?sort=b"] {
        let app: Rc<RefCell<Option<RouterHandle<TeamsRoute>>>> = Rc::default();
        let built = Rc::clone(&app);
        let router = Router::new(team("/team/Core?sort=a"), move |_: &TeamsRoute, ctx| {
            *built.borrow_mut() = Router::<TeamsRoute>::of(ctx).ok();
            Outlet::<TeamTab>::new(|_: &TeamTab, _| {
                Outlet::<ListRoute>::new(|_: &ListRoute, _| SizedBox::new(10.0, 10.0).boxed())
                    .boxed()
            })
            .boxed()
        });
        let mut t = Tester::mount(router);
        let handle = app.borrow().clone().expect("the shell was built");
        for to in ["/team/Core/files?sort=a", location] {
            handle.go(to).expect("the edit is made");
            t.settle();
        }

        let saved = handle.save();
        assert_eq!(saved.stack()[0].to_path().to_string(), location);
        assert_eq!(saved.parked().len(), 1, "{location}");
        let mut written = Restore::new(saved.stack().to_vec());
        for run in saved.parked() {
            let run = ParkedRun::new(run.at(), run.depth(), run.entries().to_vec());
            assert_eq!(written.park(run), Ok(()), "{location}");
        }

        // A page pushed with the other spelling is in the same shell, and
        // another team is not.
        handle
            .push(team("/team/CORE/files?sort=c"))
            .expect("pushed");
        t.settle();
        assert_eq!(handle.save().parked().len(), 1, "one shell, {location}");
        assert_eq!(handle.save().run_starts(), [], "one shell, {location}");
        handle.go("/team/other").expect("the edit is made");
        t.settle();
        assert_eq!(handle.save().parked().len(), 0, "another shell, {location}");
        t.finish();
    }
}
