//! The presentation capabilities a UI runtime installs on its owner reach
//! `LifecycleContext` as installed, and a bare owner reports every one of
//! them absent.

use std::any::{Any, TypeId};
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use flui_objects::RenderSizedBox;
use flui_platform::testing::MemoryStorage;
use flui_platform::{Unsupported, UnsupportedReason};
use flui_rendering::RenderUpdateImpact;
use flui_rendering::protocol::BoxProtocol;
use flui_view::__runtime::{BuildOwner, CapabilitySource, ElementTree, PresentationCapabilities};
use flui_view::RebuildReason;
use flui_view::persist::{StorageCapability, StorageHandle};
use flui_view::prelude::*;

/// What `init_state` found, one flag per capability.
#[derive(Debug, Default, PartialEq, Eq)]
struct Present {
    text_input: bool,
    clipboard: bool,
    haptics: bool,
    drag_and_drop: bool,
    textures: bool,
    storage: bool,
}

#[derive(Clone)]
struct Leaf;

impl RenderView for Leaf {
    type Protocol = BoxProtocol;
    type RenderObject = RenderSizedBox;
    fn create_render_object(&self, _ctx: &RenderObjectContext<'_>) -> Self::RenderObject {
        RenderSizedBox::shrink()
    }
    fn update_render_object(
        &self,
        _ctx: &RenderObjectContext<'_>,
        _render_object: &mut Self::RenderObject,
    ) -> RenderUpdateImpact {
        RenderUpdateImpact::NONE
    }
}

impl View for Leaf {
    fn create_element(self: std::rc::Rc<Self>) -> flui_view::element::ElementKind {
        flui_view::element::ElementKind::render_variable(self)
    }
}

#[derive(Clone, StatefulView)]
struct Asker {
    found: Rc<RefCell<Option<Present>>>,
}

struct AskerState {
    found: Rc<RefCell<Option<Present>>>,
}

impl StatefulView for Asker {
    type State = AskerState;
    fn create_state(&self, _ctx: &dyn LifecycleContext) -> Self::State {
        AskerState {
            found: Rc::clone(&self.found),
        }
    }
}

impl ViewState<Asker> for AskerState {
    fn init_state(&mut self, ctx: &dyn LifecycleContext) {
        *self.found.borrow_mut() = Some(Present {
            text_input: ctx.text_input_handle().is_some(),
            clipboard: ctx
                .capability::<flui_interaction::text_input::ClipboardCapability>()
                .is_ok(),
            haptics: ctx.haptics().is_some(),
            drag_and_drop: ctx.drag_and_drop().is_some(),
            textures: ctx.texture_registry().is_some(),
            storage: ctx.capability::<StorageCapability>().is_ok(),
        });
    }

    fn build(&self, _view: &Asker, _ctx: &dyn BuildContext) -> impl IntoView {
        Leaf
    }
}

fn found_after(install: impl FnOnce(&mut PresentationCapabilities)) -> Present {
    let found = Rc::new(RefCell::new(None));
    let mut owner = BuildOwner::new();
    install(owner.capabilities_mut());
    let mut tree = ElementTree::new();
    let root = tree.mount_root(
        &Asker {
            found: Rc::clone(&found),
        }
        .boxed(),
        &mut owner.element_owner_mut(),
    );
    owner.schedule_build_for(root, 0, RebuildReason::InitialMount);
    owner.build_scope(&mut tree);
    found.borrow_mut().take().expect("init_state ran")
}

#[test]
fn a_bare_owner_reports_every_capability_absent() {
    assert_eq!(found_after(|_| {}), Present::default());
}

/// A UI runtime's providers with storage alone registered.
struct StorageOnly;

impl CapabilitySource for StorageOnly {
    fn acquire(
        &self,
        capability: TypeId,
        _name: &'static str,
    ) -> Result<Box<dyn Any>, Unsupported> {
        if capability == TypeId::of::<StorageCapability>() {
            Ok(Box::new(StorageHandle::new(Arc::new(
                MemoryStorage::default(),
            ))))
        } else {
            Err(Unsupported::new(UnsupportedReason::NotRegistered))
        }
    }
}

#[test]
fn an_installed_capability_reaches_the_lifecycle_context_alone() {
    let found = found_after(|capabilities| {
        capabilities.capabilities = Some(Rc::new(StorageOnly));
    });
    assert_eq!(
        found,
        Present {
            storage: true,
            ..Present::default()
        }
    );
}
