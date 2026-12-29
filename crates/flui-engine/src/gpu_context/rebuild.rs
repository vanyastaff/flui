//! Device recipe, loss diagnostics, and ADR-0305 §8 device rebuild and
//! adoption for [`GpuContext`].

use std::sync::Arc;

use flui_foundation::panic::contain_os_entry;

use crate::{
    device::{
        DeviceRequestId, DeviceWaker, HostDevice,
        domain::DeviceDomain,
        recipe::{DeviceRecipe, GpuDevice},
    },
    error::{DeviceRequestRefusal, Error, Result},
    executor::SlotId,
    frame::painter_reports::PainterReports,
    gpu_context::{
        GpuContext, extent_within, offscreen_texture, pipeline_warmup::WarmUpExtent, slot_device,
        slots::ContextSlot,
    },
};

#[cfg(not(target_arch = "wasm32"))]
fn block_on<T>(request: impl std::future::Future<Output = Result<T>>) -> Result<T> {
    pollster::block_on(request)
}

#[cfg(target_arch = "wasm32")]
fn block_on<T>(request: impl std::future::Future<Output = Result<T>>) -> Result<T> {
    drop(request);
    Err(Error::DeviceRequestRefused {
        cause: DeviceRequestRefusal::NotOnThisBackend,
    })
}

/// Mark the domain lost when the driver reports the device gone, so the next
/// window frame answers [`Error::DeviceLost`] instead of failing blind. The
/// device's other errors go to the record the domain installed when it was
/// made (`device::frame_errors`, ADR-0460 §1).
///
/// wgpu calls the closure from inside its own calls (a submit, a poll,
/// `Device::destroy`), so it is an entry from outside the crate: the log (a
/// subscriber is user code), the owner's `loss_wake` and the release of the
/// domain run contained, and the domain is marked lost before any
/// of them, so a panic in one still leaves the loss recorded and never unwinds
/// through wgpu's frames. A loss reported for a domain already dropped wakes
/// nobody.
///
/// On a device an application lent, its watch tells the domain instead, and the
/// device keeps the callback it has (ADR-0554 §6). In a browser the watch waits for the loss itself.
pub(super) fn install_device_diagnostics(
    domain: &Arc<DeviceDomain>,
    loss_wake: Option<Arc<dyn Fn() + Send + Sync>>,
) {
    if let Some(watch) = domain.watch() {
        if domain.uses_error_scopes() {
            // A browser's loss is a promise that any number wait on, so the
            // application's callback stays beside this one.
            let watch = watch.clone();
            domain
                .device()
                .set_device_lost_callback(move |_reason, _message| watch.lost());
        }
        watch.tell_of_loss(domain, loss_wake);
        return;
    }
    let device = domain.device();
    let lost = Arc::downgrade(domain);
    device.set_device_lost_callback(move |reason, message| {
        let domain = lost.upgrade();
        if let Some(domain) = &domain {
            domain.mark_lost();
        }
        contain_os_entry("wgpu device lost", || {
            tracing::error!(reason.public = ?reason, detail.public = %message, "wgpu device lost: the GPU context is gone");
        });
        // A context already retired has no owner waiting on this loss.
        if let (Some(_), Some(wake)) = (&domain, &loss_wake) {
            contain_os_entry("wgpu device lost wake", || wake());
        }
        // This may be the last reference to the domain, whose `Drop` polls the
        // device once more.
        contain_os_entry("wgpu device lost release", move || drop(domain));
    });
}

impl GpuContext {
    /// Call `wake` whenever the driver reports this context's device lost,
    /// after the device is marked lost: an owner that replaces a lost context
    /// itself (the web, ADR-0305 §8) hears of the loss with no frame to find
    /// it. `wake` only schedules the owner, since the driver may report the
    /// loss from inside a call of the context.
    pub fn on_device_lost(&mut self, wake: Arc<dyn Fn() + Send + Sync>) {
        self.loss_wake = Some(Arc::clone(&wake));
        install_device_diagnostics(&self.domain, Some(wake));
    }

    /// Start asking for a new device on the context's instance under
    /// `ticket` (ADR-0305 §8).
    pub(super) fn request(&mut self, ticket: DeviceRequestId, answered: DeviceWaker) -> Result<()> {
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.requested = None;
        }
        // Join any warm-up still building on the lost device before a new
        // device is created on another thread (avoids Vulkan loader races
        // under `InstanceFlags::DEBUG`).
        self.warmup = None;
        #[cfg(test)]
        if self.faults.consume_failing_rebuild() {
            return Err(Error::NoSupportedGpu { tried: Vec::new() });
        }
        let compatible = self
            .slots
            .iter()
            .find_map(|(_, record)| match &record.target {
                ContextSlot::Window(window) => window.surface(),
                ContextSlot::Offscreen(_) | ContextSlot::Standing(_) => None,
            });
        let adapter = block_on(self.recipe.adapter(&self.instance, compatible))?;
        #[cfg(not(target_arch = "wasm32"))]
        {
            let recipe = self.recipe;
            #[cfg(test)]
            let hold = self.faults.take_request_hold();
            self.requested = Some(crate::device::worker::DeviceWorker::start(
                ticket,
                answered,
                move || {
                    #[cfg(test)]
                    if let Some(held) = hold {
                        let _released = held.recv();
                    }
                    let (device, queue) = pollster::block_on(recipe.device(&adapter))?;
                    Ok((adapter, device, queue))
                },
            )?);
            Ok(())
        }
        #[cfg(target_arch = "wasm32")]
        {
            let _unanswered = (adapter, ticket, answered);
            Err(Error::DeviceRequestRefused {
                cause: DeviceRequestRefusal::NotOnThisBackend,
            })
        }
    }

    /// Put the device the request under `ticket` answered in place of the
    /// lost one, and configure every slot on it again; `None` while the
    /// request is still asking.
    #[cfg_attr(
        target_arch = "wasm32",
        expect(
            clippy::unused_self,
            clippy::needless_pass_by_ref_mut,
            clippy::unnecessary_wraps,
            reason = "wasm32 has no worker to request a device on, so every request is refused \
                      through the shape the backend trait shares with native"
        )
    )]
    pub(super) fn install_requested(
        &mut self,
        ticket: DeviceRequestId,
    ) -> Option<Result<Vec<(SlotId, Error)>>> {
        #[cfg(not(target_arch = "wasm32"))]
        {
            let Some(mut worker) = self.requested.take() else {
                return Some(Err(Error::DeviceRequestRefused {
                    cause: DeviceRequestRefusal::NoRequestWaiting,
                }));
            };
            if worker.request_id() != ticket {
                return Some(Err(Error::DeviceRequestRefused {
                    cause: DeviceRequestRefusal::NoRequestWaiting,
                }));
            }
            let Some(answer) = worker.try_answer() else {
                self.requested = Some(worker);
                return None;
            };
            Some(answer.map(|(adapter, device, queue)| self.install(adapter, device, queue)))
        }
        #[cfg(target_arch = "wasm32")]
        {
            let _ = ticket;
            Some(Err(Error::DeviceRequestRefused {
                cause: DeviceRequestRefusal::NotOnThisBackend,
            }))
        }
    }

    /// Adopt `probed`, a device the owner's probe answered in an instance of
    /// its own, in place of the device whose rebuilds were given up
    /// (ADR-0305 §8), then configure every slot on it as a rebuild does.
    pub(super) fn adopt(&mut self, probed: GpuDevice) -> Vec<(SlotId, Error)> {
        let GpuDevice {
            instance,
            adapter,
            device,
            queue,
            recipe,
        } = probed;
        self.warms_pipelines = true;
        self.leave_instance(instance, recipe);
        self.install(adapter, device, queue)
    }

    /// Draws on `host` from now on, in place of the device before it, one an application
    /// lent or the engine's own, lost or not, and answers the slots it could not
    /// configure there. Nothing drawn on the old device is kept: every slot's
    /// next frame is drawn whole. The memory budget and whether pipelines are warmed up are now what
    /// `host` says, and the application alone replaces the device from here on.
    ///
    /// # Errors
    /// [`Error::DeviceLost`] and [`Error::GpuErrorHandlerReplaced`] for a device
    /// whose watch says so, [`Error::HostDeviceLimits`] for one the engine cannot draw on,
    /// each of which leaves the context on the one it has.
    pub fn replace_host_device(&mut self, host: HostDevice) -> Result<Vec<(SlotId, Error)>> {
        host.check()?;
        let HostDevice {
            instance,
            adapter,
            device,
            queue,
            watch,
            memory_budget,
            warms_pipelines,
        } = host;
        let domain = DeviceDomain::on_host_device(Arc::new(device), Arc::new(queue), watch);
        let _engine = domain.enter();
        self.warms_pipelines = warms_pipelines;
        self.set_memory_budget(memory_budget);
        self.leave_instance(instance, DeviceRecipe::HostDevice);
        Ok(self.install_on(adapter, domain))
    }

    /// Whether the device the context draws on is there and heard, so that a
    /// frame may be drawn: what each frame would answer otherwise.
    ///
    /// # Errors
    /// [`Error::DeviceLost`], and [`Error::GpuErrorHandlerReplaced`] on a
    /// device an application lent whose watch was displaced.
    pub fn host_device_stands(&self) -> Result<()> {
        if self.rebuilding || self.domain.is_lost() {
            return Err(Error::DeviceLost);
        }
        if (self.domain.watch()).is_some_and(crate::device::DeviceWatch::is_displaced) {
            return Err(Error::GpuErrorHandlerReplaced);
        }
        Ok(())
    }

    /// Lets the instance and the windows' surfaces of a device go for
    /// `instance`, whose next device `recipe` asks for.
    fn leave_instance(&mut self, instance: wgpu::Instance, recipe: DeviceRecipe) {
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.requested = None;
        }
        self.rebuilding = true;
        self.instance = instance;
        self.recipe = recipe;
        for (_, record) in self.slots.iter_mut() {
            if let ContextSlot::Window(window) = &mut record.target {
                window.release();
            }
        }
    }

    /// Put the device `adapter` gave in place of the lost one and configure
    /// every slot on it.
    pub(super) fn install(
        &mut self,
        adapter: wgpu::Adapter,
        device: wgpu::Device,
        queue: wgpu::Queue,
    ) -> Vec<(SlotId, Error)> {
        self.install_on(
            adapter,
            DeviceDomain::new(Arc::new(device), Arc::new(queue)),
        )
    }

    /// Put the device of `domain`, which `adapter` gave, in place of the one before and configure
    /// every slot on it. What the old device made goes first.
    fn install_on(
        &mut self,
        adapter: wgpu::Adapter,
        domain: Arc<DeviceDomain>,
    ) -> Vec<(SlotId, Error)> {
        self.rebuilding = true;
        self.painter = None;
        self.warmup = None;
        self.blit = None;
        self.painter_reports = PainterReports::default();
        // The ledger counted the old device's objects; the windows forget
        // their charges with it. The application's budget stays.
        self.kept_memory = None;
        for (_, record) in self.slots.iter_mut() {
            record.leave_device();
        }
        self.programs = self.programs.on_a_new_device();
        self.can_mipmap_wide = crate::resources::mipmap::can_mipmap_wide_images(&adapter);
        self.warm_up_extent = WarmUpExtent::of(&adapter.get_info());
        self.adapter = adapter;
        self.domain = domain;
        install_device_diagnostics(&self.domain, self.loss_wake.clone());
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.pipeline_store = self
                .pipeline_store
                .take()
                .and_then(|lost| lost.restart(self.domain.device(), &self.adapter.get_info()));
        }
        #[cfg(test)]
        {
            self.faults.builds.devices += 1;
        }
        let max_dim = self.max_texture_dimension();
        let Self {
            adapter,
            domain,
            slots,
            refusals,
            ..
        } = self;
        let gpu = slot_device(adapter, domain);
        for (id, record) in slots.iter_mut() {
            let rebuilt = match &mut record.target {
                ContextSlot::Offscreen(entry) => {
                    let made = offscreen_texture(domain, max_dim, entry.size, entry.format);
                    entry.texture = made.as_ref().ok().cloned();
                    entry.last_frame = None;
                    made.map(|_| true)
                }
                // Its next frame makes the image, where the device takes one of its size.
                ContextSlot::Standing(entry) => {
                    extent_within(max_dim, entry.target_format().1).map(|_| true)
                }
                ContextSlot::Window(window) => {
                    window.rebuild(&gpu).map(|()| window.surface().is_some())
                }
            };
            crate::pulse::beat();
            match rebuilt {
                Ok(holds_target) => refusals.served(id, holds_target),
                Err(error) => refusals.refuse(id, error),
            }
        }
        self.rebuilding = false;
        self.warm_every_slot();
        let slots = &self.slots;
        let refused = self.refusals.take(|id| slots.get(id).is_some());
        // Logged once the install is committed: a subscriber is code the
        // context does not own, and one that panics here leaves a context
        // that renders. A rebuild asks the same backend again, which may
        // answer with another adapter than the lost device's.
        if let Some(report) = self.device_report() {
            tracing::info!(
                target: "flui.gpu",
                { event.public = "gpu_device_installed", report.public = %report },
                "GPU device installed"
            );
        }
        refused
    }
}

#[cfg(all(test, feature = "testing"))]
mod tests {
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    use super::install_device_diagnostics;
    use crate::{device::domain::DeviceDomain, tests::support::PanickingSubscriber};

    /// Destroy the device and poll it: wgpu reports the loss from inside the
    /// poll, so a panic the callback let out unwinds out of this call.
    fn lose(domain: &DeviceDomain) {
        let device = domain.device();
        device.destroy();
        let _polled = device.poll(wgpu::PollType::Poll);
    }

    fn domain() -> Arc<DeviceDomain> {
        let (device, queue) = crate::tests::support::noop_device_and_queue();
        DeviceDomain::new(device, queue)
    }

    #[test]
    fn a_panicking_loss_wake_stays_inside_the_device_lost_callback() {
        let domain = domain();
        let woken = Arc::new(AtomicUsize::new(0));
        let wake = {
            let woken = Arc::clone(&woken);
            Arc::new(move || {
                woken.fetch_add(1, Ordering::SeqCst);
                panic!("the owner's wake panicked");
            })
        };
        install_device_diagnostics(&domain, Some(wake));

        let destroyed = flui_foundation::panic::catch(|| lose(&domain));

        assert!(destroyed.is_ok(), "the wake's panic left wgpu's callback");
        assert_eq!(woken.load(Ordering::SeqCst), 1, "the wake ran once");
        assert!(domain.is_lost(), "the loss is recorded before the wake");
    }

    #[test]
    fn a_panicking_subscriber_still_marks_the_device_lost_and_wakes_the_owner() {
        let domain = domain();
        let woken = Arc::new(AtomicUsize::new(0));
        let wake = {
            let woken = Arc::clone(&woken);
            Arc::new(move || {
                woken.fetch_add(1, Ordering::SeqCst);
            })
        };
        install_device_diagnostics(&domain, Some(wake));

        let destroyed = tracing::subscriber::with_default(PanickingSubscriber, || {
            flui_foundation::panic::catch(|| lose(&domain))
        });

        assert!(
            destroyed.is_ok(),
            "the subscriber's panic left wgpu's callback"
        );
        assert!(domain.is_lost());
        assert_eq!(
            woken.load(Ordering::SeqCst),
            1,
            "the wake ran after the log panicked"
        );
    }

    #[test]
    fn the_loss_wake_finds_the_domain_already_marked_lost() {
        let domain = domain();
        let seen_lost = Arc::new(AtomicUsize::new(0));
        let wake = {
            let seen_lost = Arc::clone(&seen_lost);
            let domain = Arc::downgrade(&domain);
            Arc::new(move || {
                let lost = domain.upgrade().is_some_and(|domain| domain.is_lost());
                seen_lost.store(1 + usize::from(lost), Ordering::SeqCst);
            })
        };
        install_device_diagnostics(&domain, Some(wake));

        lose(&domain);

        assert_eq!(
            seen_lost.load(Ordering::SeqCst),
            2,
            "the wake ran (1) and read the domain as lost (2)"
        );
    }

    #[test]
    fn a_loss_of_a_dropped_domain_wakes_nobody() {
        let domain = domain();
        let device = domain.device().clone();
        let woken = Arc::new(AtomicUsize::new(0));
        let wake = {
            let woken = Arc::clone(&woken);
            Arc::new(move || {
                woken.fetch_add(1, Ordering::SeqCst);
            })
        };
        install_device_diagnostics(&domain, Some(wake));
        drop(domain);

        device.destroy();
        let _polled = device.poll(wgpu::PollType::Poll);

        assert_eq!(woken.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn a_panicking_subscriber_stays_inside_the_uncaptured_error_callback() {
        let domain = domain();
        install_device_diagnostics(&domain, None);
        let device = domain.device();

        // A texture of no extent fails validation with no error scope open,
        // so wgpu reports it to the uncaptured-error callback.
        let reported = tracing::subscriber::with_default(PanickingSubscriber, || {
            flui_foundation::panic::catch(|| {
                let _texture = device.create_texture(&wgpu::TextureDescriptor {
                    label: None,
                    size: wgpu::Extent3d {
                        width: 0,
                        height: 0,
                        depth_or_array_layers: 1,
                    },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format: wgpu::TextureFormat::Rgba8Unorm,
                    usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
                    view_formats: &[],
                    texture_binding_view_dimension: None,
                });
            })
        });

        assert!(
            reported.is_ok(),
            "the subscriber's panic left wgpu's callback"
        );
    }
}
