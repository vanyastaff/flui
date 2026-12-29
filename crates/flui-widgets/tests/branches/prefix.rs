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

/// A `go` that changes a query, and how the prefix is written, leaves a stack
/// that opens again as it was saved, with the tab of the shell it shows.
#[test]
fn a_prefix_printed_otherwise_starts_a_run_of_its_own() {
    // The location gone to, and how many tabs are parked under it.
    for (location, parks) in [
        ("/team/Core/files?sort=b", 1),
        ("/team/core/files?sort=b", 0),
    ] {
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
        assert_eq!(saved.stack(), [team(location)]);
        assert_eq!(saved.stack()[0].to_path().to_string(), location);
        assert_eq!(saved.parked().len(), parks, "{location}");
        let mut written = Restore::new(saved.stack().to_vec());
        for run in saved.parked() {
            let run = ParkedRun::new(run.at(), run.depth(), run.entries().to_vec());
            assert_eq!(written.park(run), Ok(()), "{location}");
        }
        t.finish();
    }
}
