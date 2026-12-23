//! What to log, as whom, and in what shape.

use tracing::Subscriber;
use tracing_subscriber::filter::Targets;
use tracing_subscriber::layer::SubscriberExt as _;
use tracing_subscriber::registry::LookupSpan;
use tracing_subscriber::{Layer as _, Registry};

use crate::backend::PlatformLayer;
use crate::filter::{FilterConfig, FilterError};
use crate::identity::AppIdentity;
use crate::ownership::LogBridgePolicy;

/// Shape of the desktop formatter's output.
///
/// Consulted only by the desktop backend; the native sinks have their own,
/// non-negotiable formats.
///
/// Non-exhaustive because one variant is behind a feature flag, so this enum's
/// shape is not a constant of the API — any crate anywhere in the graph
/// enabling `hierarchical` adds a variant to everyone's build through feature
/// unification. Requiring the wildcard arm up front is what stops that from
/// turning into a downstream compile error nobody asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[non_exhaustive]
pub enum DesktopFormat {
    /// One line per event.
    #[default]
    Compact,

    /// A span tree printed when each root span closes, via `tracing-forest`.
    ///
    /// Readable for a nested build/layout/paint pass, useless for streaming
    /// output — nothing is printed until the root span ends.
    #[cfg(feature = "hierarchical")]
    Hierarchical,
}

/// Everything FLUI's default backend needs to know.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LogConfig {
    identity: AppIdentity,
    filter: FilterConfig,
    desktop_format: DesktopFormat,
    log_bridge_policy: LogBridgePolicy,
}

impl LogConfig {
    /// Start from the defaults: an unidentified application, `info,wgpu=warn`
    /// overridable by `RUST_LOG`, and compact desktop output.
    pub fn builder() -> LogConfigBuilder {
        LogConfigBuilder {
            config: Self::default(),
        }
    }

    /// How the application names itself to the native sinks.
    #[inline]
    #[must_use]
    pub fn identity(&self) -> &AppIdentity {
        &self.identity
    }

    /// Which events are selected.
    #[inline]
    #[must_use]
    pub fn filter(&self) -> &FilterConfig {
        &self.filter
    }

    /// Shape of the desktop formatter's output.
    #[inline]
    #[must_use]
    pub fn desktop_format(&self) -> DesktopFormat {
        self.desktop_format
    }

    /// Whether managed setup may install the `log` compatibility bridge.
    #[inline]
    #[must_use]
    pub fn log_bridge_policy(&self) -> LogBridgePolicy {
        self.log_bridge_policy
    }

    pub(crate) fn without_env_override(&self) -> Self {
        let mut fallback = self.clone();
        fallback.filter = self.filter.clone().without_env_var();
        fallback
    }

    /// Build FLUI's default subscriber: a registry and a filtered native sink.
    ///
    /// Nothing global happens here. The result is an ordinary value that a
    /// caller can stack further layers onto before handing it to
    /// [`install_subscriber`](crate::ownership::install_subscriber). Its
    /// filter is the directives as written: a filter above the build's ceiling
    /// is reported only by the subscriber [`setup`](crate::setup) installs
    /// (see [the build's ceiling](crate::filter#the-builds-ceiling)).
    ///
    /// ```rust
    /// use flui_log::config::LogConfig;
    /// use tracing_subscriber::layer::SubscriberExt as _;
    ///
    /// let subscriber = LogConfig::default().subscriber()?;
    /// // The application's own layer sits above FLUI's default stack.
    /// let _with_extra = subscriber.with(tracing_subscriber::filter::LevelFilter::TRACE);
    /// # Ok::<(), flui_log::filter::FilterError>(())
    /// ```
    ///
    /// # Errors
    ///
    /// Returns [`FilterError`] when the directives (or the environment variable
    /// overriding them) do not parse. No subscriber is built in that case.
    pub fn subscriber(
        &self,
    ) -> Result<
        impl Subscriber + for<'lookup> LookupSpan<'lookup> + Send + Sync + 'static + use<>,
        FilterError,
    > {
        Ok(self.subscriber_filtered_by(self.filter.targets()?))
    }

    /// FLUI's default stack, filtered by `filter`: this configuration's
    /// resolved directives, or those with the ceiling report admitted
    /// ([`crate::filter::admitting_the_ceiling_report`]).
    pub(crate) fn subscriber_filtered_by(
        &self,
        filter: Targets,
    ) -> impl Subscriber + for<'lookup> LookupSpan<'lookup> + Send + Sync + 'static + use<> {
        let platform = PlatformLayer::platform_default(self);
        // `mark!` is nothing without debug assertions, and so is its layer.
        let marks = cfg!(debug_assertions).then(crate::marks::layer);
        Registry::default()
            .with(platform.with_filter(filter))
            .with(marks)
    }
}

/// Builder for [`LogConfig`].
#[derive(Debug, Clone)]
#[must_use = "a builder does nothing until `build` is called"]
pub struct LogConfigBuilder {
    config: LogConfig,
}

impl LogConfigBuilder {
    /// Set how the application names itself to the native sinks.
    pub fn identity(mut self, identity: AppIdentity) -> Self {
        self.config.identity = identity;
        self
    }

    /// Set which events are selected.
    pub fn filter(mut self, filter: FilterConfig) -> Self {
        self.config.filter = filter;
        self
    }

    /// Set the shape of the desktop formatter's output.
    pub fn desktop_format(mut self, format: DesktopFormat) -> Self {
        self.config.desktop_format = format;
        self
    }

    /// Set whether managed setup may install the `log` compatibility bridge.
    pub fn log_bridge_policy(mut self, policy: LogBridgePolicy) -> Self {
        self.config.log_bridge_policy = policy;
        self
    }

    /// Finish the configuration.
    #[must_use]
    pub fn build(self) -> LogConfig {
        self.config
    }
}
