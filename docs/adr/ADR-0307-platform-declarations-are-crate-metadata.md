# ADR-0307: Platform declarations are crate metadata

- **Status:** Implemented (2026-11-03)
- **Date:** 2026-11-03
- **Revised:** 2027-01-01: Confirmation names `ios_package::tests` functions directly.
- **Supersedes:** [ADR-0154](ADR-0154-capability-crates.md) §6 (the linked set and its features:
  the crates the built artifact links, with the features its build enables, in place of every
  package `cargo metadata` resolves with its unified features), §7 (where declarations live and
  their keys: a versioned `declares` table in any crate, in place of the illustrative schema) and,
  in §8, the step of `flui add` that writes declarations; ADR-0154's other decisions and the rest
  of §8 stand. [ADR-0255](ADR-0255-mobile-and-web-hosts.md) decision 6 only (the manifest lines
  capability crates contribute through `[package.metadata.flui.capability]` declarations in
  marker-delimited blocks: the CLI writes the manifest whole, §4); its other manifest lines stand
- **Superseded-by:** [ADR-0351](ADR-0351-a-linux-window-and-its-desktop-entry-carry-the-application-id.md)
  for §4's condition on the Linux desktop entry only (every Linux build writes it, with
  `StartupWMClass`); [ADR-0361](ADR-0361-a-package-owns-only-the-file-types-its-application-defines-and-states-one-build-number.md)
  for §4's Apple file types only (only a type the application crate declares and the system does
  not is exported and owned)
  [ADR-0371](ADR-0371-before-the-first-release-no-xtask-gate-holds-a-rule-about-the-sources.md)
  for the `xtask workspace` gate only (Confirmation): the rule stands and its reader confirms it.
- **Superseded-by:** [ADR-0377](ADR-0377-non-rust-code-on-android-and-apple-is-a-leaf-by-rule.md)
  for §4's provider authority only (the Gradle path writes `${applicationId}.<suffix>`, so a
  variant's suffixed id reaches it; the SDK-tools path writes `flui.toml`'s id)
- **Related:** [ADR-0280](ADR-0280-http-is-a-capability-of-the-host.md) (the HTTP capability, whose Android
  stack needs the network permission); [ADR-0088](ADR-0088-official-packages-sdk-and-facade.md)
  (facade features)

## Context and problem statement

An application's manifests have to declare what the code it links needs: a permission on
Android, a usage string, an entitlement or an accessed API on Apple. A missing one fails at run
time, often without saying why. Before this decision FLUI stated its own needs as literals in the
CLI:

| Need | Of | Stated as |
|---|---|---|
| `android.permission.VIBRATE` | `flui-native`'s haptic patterns | a line of the scaffolded `AndroidManifest.xml`, copied once by `flui create` |
| `android.permission.INTERNET` | `flui-app`'s HTTP capability (`HttpURLConnection`) | **nowhere**: every exchange on Android failed with a `SecurityException` |
| `NSPrivacyAccessedAPICategorySystemBootTime`, `…FileTimestamp` | `flui-native`, `flui-assets`, `std::fs` | a constant in `flui-cli`'s iOS packager |

ADR-0154 §7 put declarations in `[package.metadata.flui.capability]`, a table of capability crates
named by `Capability::NAME`. The first crates that need a declaration are not capability crates
but the core host and the built-in capabilities of `flui-app`.

Where does a crate state what it needs from the manifests, so that an application declares
exactly what it links and nothing is a second copy in the CLI?

## Decision drivers

- One source per fact: the crate that needs a declaration states it, next to the code that needs
  it, and the CLI holds no list of anyone's needs.
- A Cargo feature removes its code and its declarations together (ADR-0154 §7).
- Strict: a mistyped key fails the build naming the crate, never a silently missing permission.
- Room to grow without breaking: usage strings, entitlements, background modes, `<queries>`,
  intent filters and MSIX capabilities come with later crates; a crate written for a newer CLI
  must be refused by name, not half-applied.
- No build script patches a manifest (ADR-0154 option 7).

## Considered options

1. Declarations only in capability crates; the core's needs stay literals in the CLI.
2. **A `declares` table any crate of the graph may hold, versioned (chosen).**
3. One registry file in the CLI that maps crate names to their needs.

## Decision

Chosen option: 2.

### 1. Any crate states its needs in `[package.metadata.flui.declares]`

The table may sit in any crate an application links: the core, an official package, a
capability crate, a third party's crate. `[package.metadata.flui.capability] name` stays what
ADR-0154 makes it, the link between a capability crate and `Capability::NAME` for `flui add`; it
holds no declarations.

```toml
[package.metadata.flui.declares]
schema = 1

# Whatever the crate's features.
[package.metadata.flui.declares.android]
permissions = ["android.permission.VIBRATE"]

# Only while the crate's `http` feature is enabled.
[package.metadata.flui.declares.features.http.android]
permissions = ["android.permission.INTERNET"]
```

### 2. Versioned, strict, keys with their first consumer

- `schema` is required. A value the CLI does not read is refused with the crate's name and "update
  flui-cli"; a key the CLI does not know is refused with the crate's name and the key. The reader's
  types use `deny_unknown_fields`. They are private to the `flui` binary, so `#[non_exhaustive]`
  would change nothing: the version number is what keeps the schema open.
- Version 1 has `android.permissions` and `apple.privacy.accessed-apis`, at the top and under
  `features.<feature>`. A permission is two or more dot-separated ASCII Java identifiers, so no
  value can break out of its attribute. An accessed API is a `category`, one of Apple's five
  required-reason categories by its manifest name, and one or more `reasons`, each an
  approved-reason code (four upper-case hexadecimal digits, `.`, a number). Neither is a free
  string.

```toml
[[package.metadata.flui.declares.apple.privacy.accessed-apis]]
category = "NSPrivacyAccessedAPICategoryFileTimestamp"
reasons = ["C617.1"]
```

- Version 2 adds `android.dex`, `android.java` and `android.proguard`: the compiled Java classes a
  crate ships, the directory of their sources and the R8 rules that keep what native code reaches
  in them, each a path inside the crate (relative, `/`-separated, never `..`) that must name a
  file or a directory. A crate stating `schema = 1` cannot use them, so an older CLI refuses such a
  crate by its version, not by an unknown key.

```toml
[package.metadata.flui.declares]
schema = 2

[package.metadata.flui.declares.android]
dex = "android/classes.dex"
java = "android/java"
proguard = "android/proguard-rules.pro"
```

- Version 3 adds what the application opens, at the top of the table and under
  `features.<feature>`:
  - `url-schemes`, its own URL schemes: RFC 3986 schemes of two characters or more (Windows reads
    a one-letter one in a launch's arguments as a drive), kept in lower case, with no web or
    system scheme (`http`, `https`, `file`, `content`, `data`, `javascript`, `about`);
  - `associated-domains`, the web domains whose `https` links open it: host names without a
    scheme, a path or `*`, kept in lower case;
  - `file-types`, the file types it opens: each an `extension` (1 to 32 letters and digits), a
    `mime` type (RFC 6838 restricted names) and the `name` the system shows.

  Each value is checked before a manifest carries it, so none can break out of its attribute. Two
  crates that give one extension two MIME types are refused, since the system opens a file as one
  type. Without these keys the operating system never hands the application its links or files,
  so a crate that uses them states `schema = 3`. The links are the application's own: `url-schemes`
  and `associated-domains` (its own or a feature's) in a crate another crate of the build links,
  by a normal or build edge, are refused by name. `#[flui::main]` reads the same `url-schemes`,
  `associated-domains` and `file-types` of the crate it marks as it compiles, a feature's under
  `cfg!`, as an `OpenDeclarations` value, and the run that function starts admits them unless the
  application gives `Application::declares`, so the URLs the application admits (ADR-0330 §5) are
  the ones its manifests register.

```toml
[package.metadata.flui.declares]
schema = 3
url-schemes = ["notes"]
associated-domains = ["notes.example.com"]

[[package.metadata.flui.declares.file-types]]
extension = "note"
mime = "application/x-notes-note"
name = "Note"
```

- Version 4 adds `android.providers`, at the top and under `features.<feature>.android`: the
  content providers a crate ships, each a `class` (two or more dot-separated ASCII Java
  identifiers, the grammar of a permission) and an `authority`, the suffix of the authority it
  serves under (one or more dot-separated parts of lower-case ASCII letters and digits, each
  starting with a letter, at most 64 bytes). The authority Android registers is the application's
  Android package (the `applicationId`), a `.` and the suffix, so two applications on one device
  never claim one. The element is always `android:exported="false"` with
  `android:grantUriPermissions="true"`: a declared provider serves only the URIs its crate grants
  per intent, and neither attribute has a key. Two crates that give one suffix two classes, or one
  class two suffixes, are refused by name, since Android registers one provider per authority and
  the manifest merger one element per class; one pair declared twice joins. Without the element
  Android never starts the provider, so a crate that uses the key states `schema = 4`.

```toml
[package.metadata.flui.declares]
schema = 4

[[package.metadata.flui.declares.android.providers]]
class = "dev.flui.system.FluiDocuments"
authority = "flui.documents"
```

- A key arrives with the first crate that needs it. A key an older CLI could safely ignore needs no
  new version; one whose absence would build a wrong app raises `schema`.
- `features.<name>` must name a feature of the crate.

### 3. The CLI joins the graph it builds

For each target it builds, the CLI reads two things in the application's directory. `cargo tree
--target <triple>` over normal edges, without procedural macros, lists the crates the artifact
links and the features the build enables for each, resolved as `cargo build` resolves them, for
the member the build compiles or for what cargo builds there by default (the package of the
directory, or at a workspace's root its default member). A root whose default members are several
selects no application: one application's manifests do not join another's declarations, so such a
build names its package. The package a build compiles is the application, and every other crate of
its build a dependency, even where one depends on it. `cargo metadata --filter-platform <triple>`
gives each crate's table and the edges between the crates. A crate is one package id throughout:
cargo is asked for the package the build compiles by its id, and each line of the listing is
matched among the dependencies of the crate it is listed under, by the source its package id
names where that crate depends on two packages of one name and version (a registry the listing
names by its configured name is read back to its index from cargo's configuration). The CLI takes every
linked crate's table, plus the parts of the features the build enables for it.

What the artifact does not link contributes nothing: a dependency only another target links, a
dev-dependency and a feature only one turns on, a build script's dependency, a procedural macro
and the features its own copy of a crate has. `cargo metadata` alone unifies all of these into
one graph, so its features are not read. An example links its package's dev-dependencies, and for
its build they count. The join is a set per key, in a fixed order, with the crates that asked for
each entry (`flui build -v` names them).

### 4. Where it lands

- **Android.** `flui build` writes `<project>/platforms/android/app/src/main/AndroidManifest.xml` whole on
  every build, as ADR-0255 decision 6 asks. It is FLUI's base (`templates/android/AndroidManifest.xml`)
  with the joined permissions, the label from `flui.toml` and the `cdylib` the application builds.
  Both the SDK-tools packager and Gradle read that file. The CLI writes it only when it changed,
  and it carries a generated-file header. A file at that path without the header is refused, not
  overwritten, so a hand edit is never lost silently.
  The dex files the graph declares (`android.dex`) go into the APK the packager without Gradle
  builds as `classes.dex`, `classes2.dex`, …, in crate order; a Gradle build gets the source
  directories (`android.java`) as `-Pflui.javaSources` on the `gradlew` command line (paths into
  the machine's cargo registry stay out of the committed `gradle.properties`), which the scaffolded
  script adds to its `main` source set, and the R8 rules (`android.proguard`) as
  `-Pflui.proguardFiles`, which its release build type adds to its rules; a script that does not
  read either is refused.
  What the application opens becomes intent filters on `FluiActivity`: one `VIEW` filter,
  `BROWSABLE`, with a `<data android:scheme>` per URL scheme; one with `android:autoVerify="true"`
  for the `https` links of the associated domains, a `<data android:host>` each, which Android
  verifies against each domain's `/.well-known/assetlinks.json`; and one `VIEW` filter with a
  `<data android:mimeType>` per file type.
  Each declared content provider (`android.providers`) is a `<provider>` inside `<application>`,
  after `FluiActivity`, with its class, the authority `<application id>.<suffix>`,
  `android:exported="false"` and `android:grantUriPermissions="true"`; `flui build -v` names the
  crates that declare it. Both packagers read it from the generated file unchanged.
- **Apple, what the application opens.** Both bundles' `Info.plist`, the iOS packager's and the
  macOS `.app`'s, take the same keys from one function (`build::apple_opening`): `CFBundleURLTypes`
  with the URL schemes, and per file type a uniform type the bundle exports as
  `<bundle identifier>.<extension>` (`UTExportedTypeDeclarations`, with its extension and MIME
  type) and opens as its owner (`CFBundleDocumentTypes`, `LSHandlerRank` `Owner`); iOS adds
  `LSSupportsOpeningDocumentsInPlace` `false`, so the application gets a copy of a handed file.
  The associated domains are the entitlement `com.apple.developer.associated-domains`
  (`applinks:<domain>`), which a signed build carries.
- **Linux and Windows.** When the application opens a URL scheme or a file type, `flui build linux`
  writes, beside the executable, the desktop entry
  `share/applications/<id>.desktop` (`<id>` the application id; `Exec=<executable> %U`, so a file
  arrives as a `file:` URI) and,
  for file types, the shared-mime-info package `share/mime/packages/<id>.xml` giving each MIME type
  its extension, at the paths a package installs them to below its prefix; the entry carries
  `MimeType=x-scheme-handler/<scheme>;` and each file type's MIME type. An unpackaged Windows
  application registers its schemes and file types as it runs, after the main window's first
  frame, under `HKCU\Software\Classes`: a scheme is a key named by the scheme, a file type the
  ProgID `<application id>.<extension>` (its extension under `FluiFileType`) named as a value of
  `.<extension>\OpenWithProgids`, so the application is offered in the extension's "Open with"
  list and the extension's default stays the user's choice. Each key it writes carries the
  application id as `FluiApplicationId`, and it writes a key only when no key, the user's or the
  machine's, has the name, or when the key is its own and names another executable; a key without
  that marker, or with another application's, is never touched, and a change to a file type is
  announced to the shell (`SHChangeNotify`). A release build registers by itself, a development
  build only under `flui run --register-associations`, and
  `Application::register_associations` decides over both;
  `<executable> --flui-unregister-associations` deletes the keys marked with the application's id
  and their `OpenWithProgids` values and exits, for an uninstaller. An MSIX package declares them
  as `uap:Protocol` and `uap:FileTypeAssociation` in its manifest, and a packaged process
  registers nothing.
- **Apple.** The iOS packager writes the bundle's `PrivacyInfo.xcprivacy` from the accessed APIs
  the graph of the application's target declares, joined with the application's own
  `<project>/platforms/ios/PrivacyInfo.xcprivacy`: per category, the reasons of every crate and of the
  application. Tracking and collected data stay the application's. A Rust crate links statically
  into the executable, so no per-SDK privacy bundle exists and the application's manifest carries
  the union. That is the rule React Native applies to the pods it links
  (`scripts/cocoapods/privacy_manifest_utils.rb`, `add_aggregated_privacy_manifest`: every pod's
  accessed APIs, the core's and the application's, joined per category with the reasons
  deduplicated), which settles the check ADR-0154 §7 left for this change.
- **Manifests the CLI does not write.** `flui doctor` reads the same declarations. In a FLUI
  project, `project.declarations` fails on a table `flui build` would refuse, and
  `project.android-manifest` fails on a hand-written Android manifest, listing what it lacks.
  `flui doctor --manifest <PATH>`, repeatable, checks an `AndroidManifest.xml`, an XML
  `PrivacyInfo.xcprivacy` or an XML `Info.plist` (a property list naming `CFBundleIdentifier`) the
  CLI does not write, such as an embedding project's, against the
  graph of the project in the current directory for that manifest's targets: one
  `project.manifest` check per path, each missing entry named with the crates that declare it and
  the line to add. The ids are stable, for `--json` readers. An Android file is read as written:
  Gradle's manifest merger is not run, so a file that is not the merged manifest carries a note
  saying entries library manifests merge in are not seen. A `uses-permission` marked
  `tools:node="remove"` counts as absent, as does an intent filter so marked. What the application
  opens is checked in both: an Android `VIEW` filter's `mimeType`, a `BROWSABLE` one's schemes and
  a verified one's `https` hosts, an `Info.plist`'s `CFBundleURLTypes` schemes and the extensions of
  the types its `CFBundleDocumentTypes` list; the associated domains of an Apple bundle are an
  entitlement the property list does not carry. A declared content provider counts when a
  `<provider>` of its class inside `<application>` lists an authority ending in `.<suffix>`, so a
  literal package and Gradle's `${applicationId}` both count.
- **The files on an associated domain.** `apple-app-site-association` and `assetlinks.json` live
  with the domain's owner, so the CLI does not write them. `flui doctor --domains` fetches them,
  which is the only network the command touches and why it runs only when asked: for each domain
  the graph of the Apple targets of the member `flui build` selects declares,
  `https://<domain>/.well-known/apple-app-site-association` must answer 200 without a redirect and
  name `<team>.<bundle identifier>` in an `applinks.details` entry with its `components` or
  `paths` (`project.apple-app-site-association`); for each domain of its Android targets,
  `https://<domain>/.well-known/assetlinks.json` must answer 200 as `application/json` without a
  redirect with a `delegate_permission/common.handle_all_urls` statement for the package and its
  SHA-256 certificate fingerprints (`project.assetlinks`). A file over 128 KiB, Apple's bound, is
  refused. When `flui.toml` names `[signing.apple] team`, the Apple file must name the bundle under
  that team; without it the team is not compared, and the fingerprints never are, since the CLI
  does not read the release key's certificate. Every passing check carries a note naming what was
  not compared: the team when none is named; with one, the App ID prefix, which the check takes to
  be the team while the provisioning profile states it, so a signed build whose profile names
  another prefix says which one the Apple file must use; and for Android, the fingerprints.
  The fetch is `ureq` over rustls with the platform's verifier, the client a Linux host's HTTP
  capability runs (ADR-0280), `https` only and no redirect, behind a trait the tests answer, so
  they run without a network.

### 5. `flui add` links a capability crate, which states its plugin

ADR-0154 §8's `flui add <capability>` no longer writes declarations: the crate carries them. A
capability crate states how an application registers it in `[package.metadata.flui.capability]`,
whose one key in this version is `plugin`, the path of its `Plugin` type from the crate root. The
type implements `Default`. A string holding an expression would be checked by nothing; a type path
is checked by a test of the crate itself, which compares the declared path with the type's and
needs `Plugin + Default` of it, so the declaration cannot go stale.

```toml
[package.metadata.flui.capability]
plugin = "SystemPlugin"
```

`flui add <name>` resolves `name` as the facade feature that enables one optional crate
(`system` → `flui-system`) and enables it in `Cargo.toml`, keeping the file's formatting; without
the facade, or for a name the facade does not carry and the application already depends on, it is
a crate name, added with `cargo add` from the FLUI checkout the application's other FLUI
dependencies come from when that checkout has it. It then reads the linked crate's table and
prints the registration line, `.plugin(flui::services::system::SystemPlugin::default())`, or
`flui_system::…` without the facade, with what the crate declares for each platform's manifests,
read from that platform's build whatever the host: the Android permissions of the application's
Android build and the Apple accessed APIs of its iOS build. The crate is the one the application's
dependency edge (or the facade's) resolves to. It does not
edit the application's source. A change whose crate states no plugin is undone, `Cargo.lock`
included. Linking a linked capability changes nothing. An unknown name fails with the facade's
capability features. `--json` emits one `add.done` event. `name`, which ADR-0154 §7 sketched as
`Capability::NAME`, is not a key: a crate such as `flui-system` provides several capabilities, and
a key arrives with its first consumer.

### Consequences

- Good, because an application declares exactly what it links: the `http` feature off, no network
  permission; a crate that reads no file timestamps adds no reason for them.
- Good, because the Android network permission, missing until now, is declared by the crate whose
  provider needs it, and HTTP works on Android.
- Good, because a third party's crate declares its own needs the same way, with no change to the
  CLI.
- Bad, because the manifest is no longer the application's to edit: what it adds (an icon, intent
  filters) has to come through `flui.toml` keys, which arrive with their first need.
- Bad, because each Android build runs `cargo metadata` and `cargo tree` once per ABI.

### Confirmation

- `declarations::tests::declarations_are_joined_over_the_graph_the_target_links` (a transitive
  declaration, a feature on and one off, a dependency of another target; a dev-dependency and the
  feature it turns on, a build script's dependency, a procedural macro and the feature its copy of
  a crate turns on, none of which declares anything; an example's build, for which its package's
  dev-dependencies count). `declarations::linked::tests::a_listing_reads_back_as_each_crates_features`
  (the listing of `cargo tree` as the packages and their features: one name and version from a
  registry, a fork on an encoded branch and a directory kept apart, registries listed by name or
  by index, a listing without the compiled package refused) and
  `declarations::linked::tests::a_fork_on_an_encoded_branch_keeps_its_features` (cargo's own
  listing and graph of a git dependency on `fix/a+b`);
  `declarations::tests::the_default_selection_is_what_cargo_builds_there` (the default member at a workspace's
  root, virtual or a package itself, and the package of the directory inside a member);
  `declarations::tests::only_the_application_declares_the_links_it_opens` (the package built is
  the application when an example's dev-dependency depends on it; several default members are
  refused by name); `commands::run::tests::a_desktop_run_checks_what_it_builds` (`flui run` reads
  the package `cargo run` builds, with the features it builds with);
  `declarations::tests::a_dependency_may_share_the_applications_name`;
  `build::tests::desktop_artifacts::a_desktop_entry_registers_what_the_built_member_opens` and
  `build::tests::ios_artifacts::an_ios_bundle_reads_the_declarations_of_the_built_member` (a
  packager reads the member it built, not its siblings).
- `declarations::tests::a_malformed_declaration_is_refused_by_crate` (an unknown key, a missing or
  newer schema, an unknown feature, a value that is not a permission).
- `android_manifest::tests::the_manifest_declares_what_the_linked_crates_need` reads the `flui`
  facade built for Android and finds `VIBRATE`, and `INTERNET` only with the facade's `http` on,
  so removing either crate's declaration fails it, as does counting the `http` that `flui-app`
  turns on for its own tests.
- `android_manifest::tests::the_manifest_is_rewritten_only_when_flui_wrote_it`.
- `ios_package::tests::privacy_manifest_declares_what_flui_calls` and
  `ios_package::tests::privacy_manifest_joins_the_applications_own` read the `flui` facade built for `aarch64-apple-ios`
  and finds `35F9.1` and `C617.1`, joined with an application's reasons.
- `declarations::tests::a_privacy_reason_is_an_approved_reason_code`.
- `cli_doctor::doctor_lists_what_a_manifest_lacks_of_the_crates_declarations` (the project's
  declarations and hand-written Android manifest; `--manifest` files lacking an entry, one removing
  it with `tools:node`, complete ones, a merged one without the note, privacy manifests, a binary
  property list); `cli_doctor::doctor_lists_what_a_manifest_lacks_of_what_the_application_opens`
  (intent filters lacking a scheme, an unverified domain filter, a filter removed by the merger, an
  `Info.plist` lacking a scheme and a document type, complete files),
  `android_manifest::tests::the_doctor_finds_what_the_manifest_carries` and
  `apple_opening::tests::the_doctor_finds_what_the_bundle_writes` (what the build writes reads back
  complete);
  `linux_desktop::tests::a_linux_desktop_registers_what_the_application_opens` and
  `desktop_entry_values_are_escaped`;
  `cli_doctor::doctor_checks_the_associated_domains_only_when_asked` (nothing fetched without
  `--domains`, the declarations naming the flag, `--domains` outside a project refused),
  `domains::tests::each_associated_domain_is_checked_for_both_files` (a served association and
  asset links, a redirect, a domain that cannot be fetched, a project without domains fetching
  nothing), `domains::tests::an_apple_association_names_the_application_with_what_it_opens` and
  `domains::tests::asset_links_grant_the_package_with_its_fingerprints`.
  run, a crate without a plugin undone with its lockfile, an unknown name, a crate added from the
  checkout); `commands::add::tests::a_feature_joins_the_facade_dependency_in_any_shape`;
  `flui-system`'s `the_declared_plugin_is_the_crates_default_plugin`.
- `declarations::tests::a_crates_android_code_resolves_under_the_crate` (crate order, paths
  under each crate, a disabled feature's dex); the malformed cases include a version-2 key under
  `schema = 1`, a path out of the crate and paths naming nothing.
- `android_manifest::tests::the_manifest_declares_what_the_linked_crates_need` also finds the dex
  `flui-native` declares to be the checked-in one, and its Java sources;
  `android_package::tests::libraries_and_dex_files_are_appended_where_the_platform_reads_them`;
  `gradle_project::tests::gradle_compiles_the_java_sources_the_crates_declare`.
- `cargo xtask workspace` accepts `declares` and `capability` among the `[package.metadata.flui]`
  keys.
- What the application opens: `declarations::opening::tests::what_an_application_opens_is_checked_before_a_manifest_carries_it`
  (schemes, domains, extensions, MIME types and names, each refused when malformed);
  `declarations::tests::what_the_application_opens_is_joined_over_the_graph` (case folded, a
  feature's file type only while it is on); `declarations::tests::only_the_application_declares_the_links_it_opens`
  (a dependency's domain under a feature refused, an application a test crate reaches as a
  dev-dependency kept, the test crate's own build opening none of its links); the malformed cases include a version-3 key under
  `schema = 2`, a web scheme, a URL given as a domain and one extension with two MIME types;
  `android_manifest::tests::the_activity_filters_what_the_application_opens`;
  `apple_opening::tests::a_bundle_registers_what_the_application_opens` and
  `the_keys_render_as_xml_property_list_entries`;
  `ios_package::tests::the_info_plist_registers_what_the_application_opens`; `entry::declares::tests::the_entry_carries_what_the_manifest_declares_it_opens`
  (flui-macros), `runner_open::the_entry_functions_manifest_declares_what_a_run_opens` (flui-app)
  and `cli_create::generated_basic_project_compiles` (an entry whose manifest and feature declare
  links compiles with the feature off and on).
- Content providers: `declarations::provider::tests::a_provider_names_a_java_class_and_an_authority_suffix`
  (class names and suffixes, the 64-byte bound, the authority under a package);
  `declarations::tests::a_provider_is_joined_by_its_authority` (a feature's provider only while it
  is on, one pair from a crate and its feature or from two crates joined with both declarers);
  `declarations::tests::a_provider_authority_has_one_class` (one suffix with two classes, one
  class with two suffixes, two targets that disagree, each refused naming both crates); the
  malformed cases include `android.providers` under `schema = 3`, an unknown provider key, and
  classes and suffixes that are malformed, hold `"` or `/`, or exceed 64 bytes;
  `android_manifest::tests::the_application_declares_the_providers_its_crates_ship` (the element
  after `</activity>` under `com.example.notes.flui.documents`, none without a declaration);
  `android_manifest::tests::the_doctor_finds_what_the_manifest_carries` (a provider under
  `${applicationId}` counts, one removed by the merger, of another class or another suffix does
  not); `android_package::tests::the_linked_manifest_maps_the_libraries_from_the_archive` (the
  provider reaches `aapt2` as written).

## Pros and cons of the options

### 1. Declarations only in capability crates

- Good, because it is ADR-0154 §7 as written.
- Bad, because the core's and `flui-app`'s needs stay literals in the CLI, a second copy that an
  application carries whether or not it links the code.
- Bad, because it is how the network permission went missing.

### 2. A `declares` table in any crate, versioned (chosen)

- Good, because the need sits next to the code that has it, and a feature carries both.
- Good, because the version lets a newer crate fail clearly on an older CLI.
- Bad, because every crate's table is read on every Android build.

### 3. A registry in the CLI

- Good, because nothing new appears in crate manifests.
- Bad, because third-party crates cannot be listed, and the registry drifts from the code.

## Migration

1. This change: the reader, `android.permissions`, the generated Android manifest, `flui-native`'s
   `VIBRATE` and `flui-app`'s `http`-feature `INTERNET`.
2. Done: Apple's privacy manifest, `apple.privacy.accessed-apis` in `flui-native` and
   `flui-assets`; the iOS packager's constant is gone, and the application's own
   `PrivacyInfo.xcprivacy` is still joined. The macOS bundle has no privacy manifest yet; when it
   gets one, `flui-native`'s read of the global `NSUserDefaults` (the title bar's double-click
   setting) needs a declared reason.
3. Done: the verify mode, `flui doctor`'s Project section and `--manifest`.
4. Done: `flui add <capability>` and `[package.metadata.flui.capability] plugin`, declared by
   `flui-system`.
5. Done: version 2, `android.dex`, `android.java` and `android.proguard`, declared by `flui-native`
   for `FluiActivity`,
   `FluiHost` and `FluiView` (ADR-0255 decisions 1 and 4).
6. Done: version 4, `android.providers`, declared by `flui-system` for
   `dev.flui.system.FluiDocuments` under `flui.documents`.

## More information

- Expo's config plugins (typed props with defaults, `false` to remove) remain the model for the
  application's overrides of ADR-0154 §7. They land with the first usage-string key, which is what
  they override.
