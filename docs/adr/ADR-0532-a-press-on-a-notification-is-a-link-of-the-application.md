# ADR-0532: A press on a notification is a link of the application

- **Status:** Accepted (2026-12-24)
- **Date:** 2026-12-24
- **Related:** [ADR-0339](ADR-0339-an-opened-url-has-one-destination-decided-at-the-runner.md) (where
  an opened link goes); [ADR-0254](ADR-0254-window-contract.md) §4 (the one instance a press
  reaches); [ADR-0307](ADR-0307-platform-declarations-are-crate-metadata.md) §4 (who
  registers a scheme); [ADR-0154](ADR-0154-capability-crates.md) (the crate the service is in)

## Context and problem statement

A notification outlives the process that posted it. The user may press it a second later or the next
morning, after the application was closed, updated or killed, and expects it to open the thing it
speaks of. Each system hands the press over in its own way: Windows starts a COM server or a URL,
a Linux desktop calls the application's bus name, Android fires an `Intent` kept by the system, Apple
calls a delegate that must be there before the launch ends, and a browser calls a function of the page
or of its service worker. The question: what does an application write once so that a press does the
same thing on each, whether it runs or not?

## Decision drivers

- A press after the process ended works as one before it.
- The application has one place that turns "open this" into a screen, and it exists: the `Router`.
- What the system keeps is data. A function of a widget is gone with its runtime.

## Considered options

1. A function for each notification, called when it is pressed.
2. A payload for each notification, delivered to one handler of the application, and asked for apart
   at a cold launch.
3. A link of the application for the notification and for each of its buttons.

## Decision

Chosen option: 3, because it is the only one with no second path for a cold launch.

1. **`Notification::new(title, link)`.** The link is an argument of the constructor, so a
   notification that leads nowhere is not written. Each `NotificationButton` names one too.
2. **The link reaches the application by itself.** It is of a URL scheme the application declares or,
   on the Web, of its page's origin (`OpenDeclarations::owns`). `Notifications::post` refuses any other
   (`MalformedNotification::Link`) before the system is asked, an `https` link of a declared domain
   included, which Windows and Linux open in the browser. An application whose links reach it in no way
   is refused the handle with `NotDeclared`, which names what is missing: a URL scheme, or on Linux the
   one instance a desktop calls by name. A process that does not hold that name, because it runs beside
   another instance or the session bus did not give it, is refused with `Unavailable`: the host says so
   (`OwnerPlatform::answers_the_desktop`), not the settings.
3. **A press is an opened link.** It enters where the links of the system enter and is admitted,
   routed and refused by the same rules (ADR-0339). Where the system itself can open a link it does:
   Windows by `activationType="protocol"`, a Linux desktop through
   `org.freedesktop.Application.ActivateAction` on the name the host already serves, and Android by an
   `Intent` of the link. Where the press comes back to a provider, as in a browser, the provider opens
   it with `AppLinks::open`, which `ProviderContext::app_links` hands it: from any thread, for the
   application and not for the UI runtime that posted, refused with a typed `AppLinkRefused` once the
   run ends or too many wait. Apple hands the press that starts the application to the listener there is
   as the launch ends, before any widget acquired the handle, so its provider listens from the plugin's
   registration on, with the links of the run to come (`CapabilityRegistrar::app_links`).
4. **Posting never asks the user.** `Notifications::ask` does, when the application can say why, and a
   post before it answers `Denied`.

### Consequences

- Good, because a press on a closed application needs no code of its own: it is a cold launch with a
  link.
- Good, because a notification is tested as a value, and a press in a test
  (`ScriptedNotifications::press`) takes the way of a real one through the application's `Router`.
- Bad, because an application has to declare a URL scheme to notify, and an action with no screen
  ("mark as read") is a route that acts.
- Bad, because a link is a public door: a page or another application may open it too. A route behind a
  button checks what it is asked, as every deep link must.
- Neutral, because what the user types into a notification has no place in a link. A reply field is a
  separate decision.

### Confirmation

- The compiler: a `Notification` has no constructor without a link.
- `a_malformed_notification_is_refused_before_the_system_is_asked`,
  `an_application_without_links_has_no_notifications` and
  `a_press_opens_the_link_of_what_was_pressed` (`flui-system`'s `system_it`).
- `a_service_opens_the_applications_own_links`, `an_application_no_link_reaches_has_none_of_its_own` and
  `a_link_past_the_bound_is_refused` (`flui-app`): from another thread, with the window closed, after the
  run ended, and what refuses the links altogether.
- `a_pressed_notification_opens_its_link` (`flui-native`): the call of a Linux desktop on a private
  bus.

## Pros and cons of the options

### 1. A function

- Good, because it is the shortest to write.
- Bad, because the system keeps no function: a press after the process ended does nothing, which is
  the defect such an interface ships with.

### 2. A payload and a handler

- Good, because an action without a screen is natural.
- Bad, because the application asks at its start whether a notification launched it, which is a second
  path that only a cold launch tests.
- Bad, because the handler repeats what the `Router` does: it reads a string and finds a screen.
- Bad, because Windows then needs a COM server registered with the application's executable.

### 3. A link

- Good, because one path serves the running and the closed application, and it is the one deep links
  are tested on.
- Bad, because of the declared scheme and the route for each action, above.

## More information

- A toast's `activationType="protocol"`:
  <https://learn.microsoft.com/en-us/uwp/schemas/tiles/toastschema/element-toast>.
- An action whose name begins with `app.` is activated on the application's bus name:
  <https://flatpak.github.io/xdg-desktop-portal/docs/doc-org.freedesktop.portal.Notification.html>.

Revisit for a text field in a notification, or when a page of FLUI ships a service worker.
