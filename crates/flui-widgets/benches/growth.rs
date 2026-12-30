//! One frame of each kind over 1 000, 4 000 and 16 000 items: what grows faster than the items do.
//!
//! Run `cargo bench -p flui-widgets --bench growth`, with the name of a scenario after `--` for it
//! alone. The last columns say how a time grew over a fourfold number: 4 is linear, 16 the square.

use std::time::{Duration, Instant};

use flui_foundation::ValueKey;
use flui_testing::widgets::SharedSignal;
use flui_testing::widgets::harness::{Harness, mount};
use flui_view::GlobalKey;
use flui_widgets::prelude::*;
use flui_widgets::{
    Column, Focus, GeometryObserver, GestureDetector, InsertPosition, Listener, MouseRegion,
    Opacity, Overlay, OverlayEntry, OverlayHandle, Positioned, RawButton, RepaintBoundary, Row,
    Semantics, SizedBox, Stack, Table, TableRow, TapRegion, Text, VisibilityObserver, Wrap,
};

const FRAME: Duration = Duration::from_millis(16);

#[derive(Clone, StatelessView)]
struct Keyed {
    #[view(key)]
    key: ValueKey<usize>,
    room: f64,
}
impl StatelessView for Keyed {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        SizedBox::new(10.0, self.room)
    }
}

#[derive(Clone, StatefulView)]
struct Global {
    #[view(key)]
    key: GlobalKey<GlobalState>,
}
struct GlobalState;
impl StatefulView for Global {
    type State = GlobalState;
    fn create_state(&self, _ctx: &dyn LifecycleContext) -> GlobalState {
        GlobalState
    }
}
impl ViewState<Global> for GlobalState {
    fn build(&self, _view: &Global, _ctx: &dyn BuildContext) -> impl IntoView {
        SizedBox::new(10.0, 0.01)
    }
}

#[derive(Clone, StatefulView)]
struct Reader {
    value: SharedSignal<u32>,
}
struct ReaderState {
    value: Signal<u32>,
}
impl StatefulView for Reader {
    type State = ReaderState;
    fn create_state(&self, ctx: &dyn LifecycleContext) -> ReaderState {
        ReaderState {
            value: self.value.bind(ctx),
        }
    }
}
impl ViewState<Reader> for ReaderState {
    fn build(&self, _view: &Reader, ctx: &dyn BuildContext) -> impl IntoView {
        SizedBox::new(10.0 + f64::from(self.value.get(ctx) % 2), 0.01)
    }
}

fn column(n: usize, item: impl Fn(usize) -> BoxedView) -> BoxedView {
    Column::new((0..n).map(item).collect::<Vec<_>>()).boxed()
}
fn keyed(order: impl Iterator<Item = usize>) -> BoxedView {
    Column::new(
        order
            .map(|key| {
                Keyed {
                    key: ValueKey::new(key),
                    room: 0.01,
                }
                .boxed()
            })
            .collect::<Vec<_>>(),
    )
    .boxed()
}
fn shuffled(n: usize) -> Vec<usize> {
    let mut order: Vec<usize> = (0..n).collect();
    let mut seed = 0x9E37_79B9_7F4A_7C15_u64;
    for at in (1..n).rev() {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        order.swap(at, (seed % (at as u64 + 1)) as usize);
    }
    order
}

type Prepare = Box<dyn Fn(usize) -> (Harness, Box<dyn FnOnce(&mut Harness)>)>;

fn time(prepare: &Prepare, n: usize) -> f64 {
    let runs = if n > 4_000 { 2 } else { 3 };
    (0..runs)
        .map(|_| {
            let (mut harness, act) = prepare(n);
            harness.pump_for(FRAME);
            harness.pump_for(FRAME);
            let start = Instant::now();
            act(&mut harness);
            start.elapsed().as_secs_f64() * 1e3
        })
        .fold(f64::INFINITY, f64::min)
}

/// Mounts `before` and measures the frame that shows `after` in its place.
fn swap(
    semantics: bool,
    before: impl Fn(usize) -> BoxedView + 'static,
    after: impl Fn(usize) -> BoxedView + 'static,
) -> Prepare {
    Box::new(move |n| {
        let mut harness = mount(before(n));
        if semantics {
            harness.enable_semantics();
        }
        let next = after(n);
        (harness, Box::new(move |harness| harness.swap_root(next)))
    })
}
fn act(
    view: impl Fn(usize) -> BoxedView + 'static,
    act: impl Fn(&mut Harness) + Clone + 'static,
) -> Prepare {
    Box::new(move |n| {
        let act = act.clone();
        (mount(view(n)), Box::new(move |harness| act(harness)))
    })
}
fn empty(_: usize) -> BoxedView {
    SizedBox::new(1.0, 1.0).boxed()
}

fn main() {
    let small = || SizedBox::new(10.0, 0.01);
    let rows = move |n| column(n, move |_| small().boxed());
    let tall = |n: usize| column(n, move |_| SizedBox::new(700.0, 600.0 / n as f64).boxed());
    let hover = |harness: &mut Harness| {
        for step in 0..20 {
            harness.dispatch_pointer_move(5.0, f64::from(step) * 25.0 + 3.0);
            harness.pump_for(FRAME);
        }
    };
    let press = |harness: &mut Harness| {
        for step in 0..10 {
            let y = f64::from(step) * 50.0 + 3.0;
            harness.dispatch_pointer_down(5.0, y);
            harness.dispatch_pointer_up(5.0, y);
            harness.pump_for(FRAME);
        }
    };
    let mut scenarios: Vec<(&str, Prepare)> = vec![
        ("mount", swap(false, empty, rows)),
        (
            "mount, semantics",
            swap(true, empty, |n| {
                column(n, |at| Text::new(format!("{at}")).boxed())
            }),
        ),
        (
            "mount, text",
            swap(false, empty, |n| {
                column(n, |at| Text::new(format!("{at}")).boxed())
            }),
        ),
        ("unmount", swap(false, rows, empty)),
        (
            "unmount, semantics",
            swap(
                true,
                |n| column(n, |at| Text::new(format!("{at}")).boxed()),
                empty,
            ),
        ),
        (
            "text change, semantics",
            swap(
                true,
                |n| column(n, |at| Text::new(format!("{at}")).boxed()),
                |n| column(n, |at| Text::new(format!("{}", at + 1)).boxed()),
            ),
        ),
        (
            "resize all",
            swap(false, rows, |n| {
                column(n, |_| SizedBox::new(11.0, 0.02).boxed())
            }),
        ),
        (
            "keyed: first removed",
            swap(false, |n| keyed(0..n), |n| keyed(1..n)),
        ),
        (
            "keyed: first inserted",
            swap(false, |n| keyed(1..n), |n| keyed(0..n)),
        ),
        (
            "keyed: every second removed",
            swap(false, |n| keyed(0..n), |n| keyed((0..n).step_by(2))),
        ),
        (
            "keyed: every second inserted",
            swap(false, |n| keyed((0..n).step_by(2)), |n| keyed(0..n)),
        ),
        (
            "keyed: reversed",
            swap(false, |n| keyed(0..n), |n| keyed((0..n).rev())),
        ),
        (
            "keyed: shuffled",
            swap(false, |n| keyed(0..n), |n| keyed(shuffled(n).into_iter())),
        ),
        (
            "keyed: shuffled, semantics",
            swap(true, |n| keyed(0..n), |n| keyed(shuffled(n).into_iter())),
        ),
        (
            "rows become boundaries",
            swap(false, rows, move |n| {
                column(n, move |_| RepaintBoundary::new().child(small()).boxed())
            }),
        ),
        (
            "mount boundaries",
            swap(false, empty, move |n| {
                column(n, move |_| RepaintBoundary::new().child(small()).boxed())
            }),
        ),
        (
            "unmount boundaries",
            swap(
                false,
                move |n| column(n, move |_| RepaintBoundary::new().child(small()).boxed()),
                empty,
            ),
        ),
        (
            "mount opacity",
            swap(false, empty, move |n| {
                column(n, move |_| Opacity::new(0.5).child(small()).boxed())
            }),
        ),
        (
            "mount focus",
            swap(false, empty, move |n| {
                column(n, move |_| Focus::new(small()).boxed())
            }),
        ),
        (
            "unmount focus",
            swap(
                false,
                move |n| column(n, move |_| Focus::new(small()).boxed()),
                empty,
            ),
        ),
        (
            "mount buttons",
            swap(false, empty, move |n| {
                column(n, move |_| {
                    RawButton::new(small()).on_pressed(|_| {}).boxed()
                })
            }),
        ),
        (
            "mount buttons, semantics",
            swap(true, empty, move |n| {
                column(n, move |_| {
                    RawButton::new(small()).on_pressed(|_| {}).boxed()
                })
            }),
        ),
        (
            "unmount buttons",
            swap(
                false,
                move |n| {
                    column(n, move |_| {
                        RawButton::new(small()).on_pressed(|_| {}).boxed()
                    })
                },
                empty,
            ),
        ),
        (
            "rebuild buttons",
            swap(
                false,
                move |n| {
                    column(n, move |_| {
                        RawButton::new(small()).on_pressed(|_| {}).boxed()
                    })
                },
                move |n| {
                    column(n, move |_| {
                        RawButton::new(small()).on_pressed(|_| {}).boxed()
                    })
                },
            ),
        ),
        (
            "mount tap regions",
            swap(false, empty, move |n| {
                column(n, move |_| TapRegion::new(small()).boxed())
            }),
        ),
        (
            "unmount tap regions",
            swap(
                false,
                move |n| column(n, move |_| TapRegion::new(small()).boxed()),
                empty,
            ),
        ),
        (
            "mount geometry observers",
            swap(false, empty, move |n| {
                column(n, move |_| {
                    GeometryObserver::new(|_, _| {}, small()).boxed()
                })
            }),
        ),
        (
            "move geometry observers",
            swap(
                false,
                move |n| {
                    column(n, move |_| {
                        GeometryObserver::new(|_, _| {}, small()).boxed()
                    })
                },
                move |n| {
                    column(n, move |_| {
                        GeometryObserver::new(|_, _| {}, SizedBox::new(10.0, 0.02)).boxed()
                    })
                },
            ),
        ),
        (
            "mount visibility observers",
            swap(false, empty, move |n| {
                column(n, move |_| {
                    VisibilityObserver::new(|_, _| {}, small()).boxed()
                })
            }),
        ),
        (
            "mount wrap",
            swap(false, empty, move |n| {
                Wrap::new(
                    (0..n)
                        .map(|_| SizedBox::new(10.0, 1.0).boxed())
                        .collect::<Vec<_>>(),
                )
                .boxed()
            }),
        ),
        (
            "mount stack",
            swap(false, empty, move |n| {
                Stack::new(
                    (0..n)
                        .map(|at| {
                            Positioned::new(SizedBox::new(1.0, 1.0))
                                .left(at as f64 * 0.01)
                                .top(1.0)
                                .boxed()
                        })
                        .collect::<Vec<_>>(),
                )
                .boxed()
            }),
        ),
        (
            "mount table of 4",
            swap(false, empty, move |n| {
                Table::new(
                    (0..n / 4)
                        .map(|_| {
                            TableRow::new((0..4).map(|_| SizedBox::new(1.0, 1.0).boxed()).collect())
                        })
                        .collect(),
                )
                .boxed()
            }),
        ),
        (
            "mount table row",
            swap(false, empty, move |n| {
                Table::new(vec![TableRow::new(
                    (0..n).map(|_| SizedBox::new(0.01, 1.0).boxed()).collect(),
                )])
                .boxed()
            }),
        ),
        ("mount signal readers", {
            let value = SharedSignal::new(0_u32);
            swap(false, empty, move |n| {
                let value = value.clone();
                column(n, move |_| {
                    Reader {
                        value: value.clone(),
                    }
                    .boxed()
                })
            })
        }),
    ];
    scenarios.push(("hover rows", act(tall, hover)));
    scenarios.push((
        "hover regions",
        act(
            |n: usize| {
                column(n, move |_| {
                    MouseRegion::new()
                        .on_enter(|_, _, _| {})
                        .child(SizedBox::new(700.0, 600.0 / n as f64))
                        .boxed()
                })
            },
            hover,
        ),
    ));
    scenarios.push((
        "press detectors in a column",
        act(
            |n: usize| {
                column(n, move |_| {
                    GestureDetector::new()
                        .on_tap(|_| {})
                        .child(SizedBox::new(700.0, 600.0 / n as f64))
                        .boxed()
                })
            },
            press,
        ),
    ));
    scenarios.push((
        "press through a stack of listeners",
        act(
            |n: usize| {
                Stack::new(
                    (0..n)
                        .map(|_| {
                            Listener::new()
                                .behavior(flui_interaction::pointer::HitTestBehavior::Translucent)
                                .on_pointer_down(|_, _| {})
                                .child(SizedBox::new(700.0, 600.0))
                                .boxed()
                        })
                        .collect::<Vec<_>>(),
                )
                .boxed()
            },
            press,
        ),
    ));
    scenarios.push((
        "press among tap regions",
        act(
            |n: usize| {
                column(n, move |_| {
                    TapRegion::new(SizedBox::new(700.0, 600.0 / n as f64))
                        .on_tap_outside(|_, _| {})
                        .boxed()
                })
            },
            press,
        ),
    ));
    scenarios.push((
        "focus next, 10 times",
        act(
            move |n| column(n, move |_| Focus::new(small()).boxed()),
            |harness| {
                for _ in 0..10 {
                    harness.focus_manager().focus_next();
                    harness.pump_for(FRAME);
                }
            },
        ),
    ));
    scenarios.push((
        "focus down, 10 times",
        act(
            move |n| column(n, move |_| Focus::new(small()).boxed()),
            |harness| {
                let _ = harness.focus_manager().focus_next();
                for _ in 0..10 {
                    harness
                        .focus_manager()
                        .focus_in_direction(flui_interaction::focus::FocusDirection::Down);
                    harness.pump_for(FRAME);
                }
            },
        ),
    ));
    let globals = |n: usize| -> std::rc::Rc<Vec<GlobalKey<GlobalState>>> {
        std::rc::Rc::new((0..n).map(|_| GlobalKey::new()).collect())
    };
    let of = |keys: &[GlobalKey<GlobalState>]| {
        Column::new(
            keys.iter()
                .map(|key| Global { key: key.clone() }.boxed())
                .collect::<Vec<_>>(),
        )
    };
    scenarios.push((
        "global keys mount",
        Box::new(move |n| {
            let next = of(&globals(n));
            (
                mount(empty(0)),
                Box::new(move |harness| harness.swap_root(next)),
            )
        }),
    ));
    scenarios.push((
        "global keys reversed",
        Box::new(move |n| {
            let keys = globals(n);
            let back: Vec<_> = keys.iter().rev().cloned().collect();
            let next = of(&back);
            (
                mount(of(&keys)),
                Box::new(move |harness| harness.swap_root(next)),
            )
        }),
    ));
    scenarios.push((
        "global keys to another parent",
        Box::new(move |n| {
            let keys = globals(n);
            let here = Row::new(vec![of(&keys).boxed(), of(&[]).boxed()]);
            let there = Row::new(vec![of(&[]).boxed(), of(&keys).boxed()]);
            (
                mount(here),
                Box::new(move |harness| harness.swap_root(there)),
            )
        }),
    ));
    scenarios.push((
        "global keys unmount",
        Box::new(move |n| {
            (
                mount(of(&globals(n))),
                Box::new(move |harness| harness.swap_root(SizedBox::new(1.0, 1.0))),
            )
        }),
    ));
    scenarios.push((
        "signal told to its readers",
        Box::new(move |n| {
            let value = SharedSignal::new(0_u32);
            let told = value.clone();
            (
                mount(column(n, move |_| {
                    Reader {
                        value: value.clone(),
                    }
                    .boxed()
                })),
                Box::new(move |harness| {
                    told.set(1);
                    harness.pump_for(FRAME);
                }),
            )
        }),
    ));
    scenarios.push((
        "signal readers unmount",
        Box::new(move |n| {
            let value = SharedSignal::new(0_u32);
            (
                mount(column(n, move |_| {
                    Reader {
                        value: value.clone(),
                    }
                    .boxed()
                })),
                Box::new(move |harness| harness.swap_root(SizedBox::new(1.0, 1.0))),
            )
        }),
    ));
    let entry = || OverlayEntry::new(|_| SizedBox::new(1.0, 1.0).boxed());
    let overlay = move |n: usize| {
        let handle = OverlayHandle::new();
        let mut harness = mount(Overlay::new(handle.clone()));
        harness.pump_for(FRAME);
        let entries: Vec<_> = (0..n).map(|_| entry()).collect();
        (harness, handle, entries)
    };
    scenarios.push((
        "overlay: entries inserted one by one",
        Box::new(move |n| {
            let (harness, handle, entries) = overlay(n);
            (
                harness,
                Box::new(move |harness| {
                    for entry in &entries {
                        handle.insert(entry, &InsertPosition::Top);
                    }
                    harness.pump_for(FRAME);
                }),
            )
        }),
    ));
    scenarios.push((
        "overlay: one more entry, ten times",
        Box::new(move |n| {
            let (mut harness, handle, entries) = overlay(n);
            for entry in &entries {
                handle.insert(entry, &InsertPosition::Top);
            }
            harness.pump_for(FRAME);
            (
                harness,
                Box::new(move |harness| {
                    for _ in 0..10 {
                        handle.insert(&entry(), &InsertPosition::Top);
                        harness.pump_for(FRAME);
                    }
                }),
            )
        }),
    ));
    scenarios.push((
        "overlay: entries removed one by one",
        Box::new(move |n| {
            let (mut harness, handle, entries) = overlay(n);
            for entry in &entries {
                handle.insert(entry, &InsertPosition::Top);
            }
            harness.pump_for(FRAME);
            (
                harness,
                Box::new(move |harness| {
                    for entry in &entries {
                        entry.remove();
                    }
                    harness.pump_for(FRAME);
                }),
            )
        }),
    ));
    scenarios.push((
        "nested semantics",
        swap(true, empty, |n| {
            let mut view = Text::new("leaf").boxed();
            for _ in 0..n / 40 {
                view = Semantics::new().label("level").child(view).boxed();
            }
            view
        }),
    ));
    scenarios.push((
        "nested boxes",
        swap(false, empty, |n| {
            let mut view = Text::new("leaf").boxed();
            for _ in 0..n / 40 {
                view = SizedBox::new(100.0, 100.0).child(view).boxed();
            }
            view
        }),
    ));

    let only: Vec<String> = std::env::args()
        .skip(1)
        .filter(|arg| !arg.starts_with("--"))
        .collect();
    println!(
        "{:<40} {:>9} {:>9} {:>9}  {:>5} {:>5}",
        "ms", 1_000, 4_000, 16_000, "x4", "x4"
    );
    for (name, prepare) in &scenarios {
        if !only.is_empty() && !only.iter().any(|part| name.contains(part.as_str())) {
            continue;
        }
        let mut spent = [f64::NAN; 3];
        for (at, n) in [1_000, 4_000, 16_000].into_iter().enumerate() {
            spent[at] = time(prepare, n);
            // A square that takes seconds has shown itself.
            if spent[at] > 1_500.0 {
                break;
            }
        }
        let [a, b, c] = spent;
        println!(
            "{name:<40} {a:>9.2} {b:>9.2} {c:>9.2}  {:>5.1} {:>5.1}",
            b / a,
            c / b
        );
    }
}
