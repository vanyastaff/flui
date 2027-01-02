# FLUI CLI architecture

`flui-cli` owns command parsing, project template selection, generation of
consumer dependency declarations, platform scaffolding and build
orchestration (`src/build/`), and the dev-loop source watcher
(`src/watch.rs`). It links no framework runtime crate (its FLUI dependencies
are the contract crate `flui-protocol`, `flui-driver`'s trace writer and the locks of
`flui-foundation`'s `sync`): the
runtime half of hot reload lives in `flui-hot-reload`, which the *app* links,
and the only contract between the two is a pair of environment-variable names
pinned by a dev-dependency test.

## One output policy, no logging framework

Everything the CLI prints goes through `ui::`. Human narration is styled
text on stderr; `--json` is NDJSON on stdout; warnings and errors survive
`--quiet`; diagnostics (the commands run, the probes made, the paths skipped)
are `ui::debug` lines shown under `-v` only. There is no `tracing`
subscriber and no `RUST_LOG`: with no framework runtime crate in the graph, a log
filter would have nothing to select but the CLI's own lines, and a second
voice on stderr would compete with the narration. `flui-log` is the
application's logging backend, not the CLI's.

## Mapping decisions

### Android runs build for the selected device's native ABI

The run session reads the selected device's ordered ABI list before invoking
cargo-ndk. It chooses the first supported ABI instead of forcing ARM64 on x86
emulators. Environment validation checks that ABI's exact Rust target in the
project's toolchain (`rustc --print target-libdir --target <triple>` under a
deadline, so a toolchain without rustup is read too). A target without
libraries still builds when the project's cargo configuration (or
`CARGO_UNSTABLE_BUILD_STD`) asks for `build-std` and the toolchain has
`rust-src` (`a_target_is_buildable_from_its_libraries_or_from_source`);
otherwise the refusal names the toolchain looked at (release and sysroot), its
`rustup target add` command and the `build-std` alternative, before cargo-ndk
runs. The tool installs nothing itself.

The `targetSdk` is FLUI's declared value from `platform-support.toml`, never
lowered to fit the machine: it names the behaviour changes FLUI meets. The
packager without Gradle links against the highest installed `android.jar`,
which must not be below it, and checks that, with the build-tools, before the
native build; a missing platform is `BuildError::AndroidPlatformMissing`, naming
the levels installed and the one needed (`a_platform_older_than_the_target_is_refused`
in `android_package::tests`). A failed build with hot reload disabled exits as a build failure;
there is no watcher that could repair it. `android_run_builds_the_selected_device_native_abi`
pins the target argument, missing-target admission and bounded failure through the CLI process.

Both SDK-tools APK packaging and generated Gradle projects take the Android
floor from `platform-support.toml` (`ANDROID_MIN_SDK` in
`build/platform_floor.rs`), the level the application's safe-area capture
needs. `the_link_declares_the_floor_and_the_pinned_target` pins the aapt2
invocation;
`scaffolded_platforms_ignore_and_clean_what_builds_write` checks the generated
application configuration through the CLI.

The Android package comes from `flui.toml`'s `[app] id` on every build, whichever packages the
APK. The SDK-tools path writes it into the manifest it links; for a Gradle project `flui build`
writes it into `gradle.properties` as `flui.applicationId` beside `flui.minSdk` and
`flui.targetSdk`, and the scaffolded `app/build.gradle.kts` reads it. A changed identifier
therefore reaches the APK that `flui run` then starts and copies scene plugins into by that same
package. A literal `minSdk` or `applicationId` in the script that differs, or one the build cannot
read, is a second statement and is refused before Gradle runs
(`a_build_script_states_what_flui_toml_states_or_is_refused`). The `namespace` stays as scaffolded:
it is the package of the app's own Java or Kotlin code.

### One version, one NDK and one signing key reach both packagers

`flui.toml`'s `[app] version` is SemVer, parsed when the file loads (`build/app_version.rs`), and
is the only source of every package's version: Android's `versionName` is the version as written
and its `versionCode` is `major * 10000 + minor * 100 + patch`, refused when a minor or patch
component is above 99, when the code is above Google Play's 2 100 000 000, or for `0.0.0`; Apple's
bundle versions take `major.minor.patch`. The packager without Gradle passes both to `aapt2 link`;
a Gradle project receives `flui.versionCode` and `flui.versionName`, and a literal in its script
that differs is refused (`gradle_states_the_version_the_ndk_and_the_release_key_once`).

The NDK `flui build` resolves (`ANDROID_NDK_HOME`, else the highest version under the SDK's `ndk/`,
compared by number) is exported as `ANDROID_NDK_HOME` and `ANDROID_HOME` on every `cargo ndk`
call, the scene plugin's included, and passed to Gradle as `-Pflui.ndkPath`, which the scaffolded
script reads as its `ndkPath`; an `ndkVersion` or another `ndkPath` in the script is refused. A
relative `ANDROID_HOME` or `ANDROID_NDK_HOME` is made absolute once, against the directory the
tool started in, so `cargo ndk` and Gradle get the same directory.

Invariant: a build never writes this machine's or this build's values into the committed
`gradle.properties` of the project's Android platform. That file holds the project's facts (floor, target,
package, version), the same on every machine; the NDK, the Java sources and R8 rules of the linked
crates (paths into this machine's cargo registry) and the release key go on the `gradlew` command
line as `-Pflui.…`, and the scaffolded script reads each with a fallback, so a plain `./gradlew`
still builds, with Gradle's own NDK and the debug key. A build leaves the scaffolded tree byte for
byte as it was (`a_build_leaves_the_scaffolded_project_as_it_was`), and removes those properties
from a file an older `flui build` wrote them into.

Which key signs is decided once (`build/android_signing.rs`): a debug build signs with the debug
keystore where the Android Gradle plugin keeps it (`ANDROID_USER_HOME`, `ANDROID_PREFS_ROOT` or
`ANDROID_SDK_HOME`, then Java's `user.home`: `USERPROFILE` on Windows, `HOME` elsewhere), so an APK
from either packager installs over the other's; a release build signs with `[signing.android]`
(keystore and alias), its passwords read from `FLUI_ANDROID_KEYSTORE_PASSWORD` and
`FLUI_ANDROID_KEY_PASSWORD` by `apksigner` (`env:`), `jarsigner` (`:env`) and Gradle, never written to argv or a file;
a release of an application that names no key is signed with the debug key and the build warns,
so `flui run --release` still installs. A Gradle release whose script reads no
`flui.signing.storeFile` is refused before Gradle runs, and an `app-<profile>-unsigned.apk` newer
than the signed one is refused after (`a_gradle_apk_that_is_not_signed_is_refused`). Both packagers
write `<name>-<profile>.apk`, and the packager without Gradle removes its unsigned intermediates.
It also states `android:extractNativeLibs="false"`, which the Android Gradle plugin writes itself,
so the stored, aligned libraries are mapped from the archive
(`the_linked_manifest_maps_the_libraries_from_the_archive`).

`flui build android --aab` adds the app bundle Google Play takes. Without Gradle the CLI writes it
itself (`build/android_bundle.rs`): `aapt2 link --proto-format` turns the APK's manifest into the
bundle's, the libraries, dex files and assets go under `base/`, and the two messages Play splits it
by, `BundleConfig.pb` (libraries stored at a 16 KB alignment) and `base/native.pb` (the ABI of each
library directory), are encoded field by field. The options were `bundletool build-bundle`, the
documented way, which makes every machine that builds fetch a 32 MB jar to write a ZIP and two short
messages, and a protobuf library with Google's schemas, which costs the CLI a dependency and
generated code for the same two. What the format could change under the encoder is held twice: the encoded bytes
equal `bundletool`'s own for one module (`the_messages_are_the_bytes_bundletool_writes`), and
`store-packages.yml` has `bundletool` validate a signed bundle, make the APKs Play would serve an
emulator with 16 KB pages and install them there, where the application is pressed
(`a_release_bundle_runs_on_a_device_with_16_kb_pages`). `jarsigner` signs the bundle with the key
the APK is signed with, since `apksigner` takes none; the bundle reaches the output directory only
once it is signed (`only_a_signed_bundle_reaches_the_output`). A Gradle project runs its bundle task
beside the APK's, and a bundle without a signature, which Gradle writes under the same name, is
refused (`a_gradle_bundle_that_is_not_signed_is_refused`). `--abi` names the ABIs of both packages;
a bundle with 32-bit libraries and not the 64-bit ones, which Play refuses, is refused before the
compile (`android_packages_are_refused_where_no_store_takes_them`).

`flui run --scene` pushes to one device by serial (`--device`, or the one online) and copies the
plugin with `adb -s <serial> shell run-as <AppId> cp <staged> files/<lib>`, each word its own
argument, since `adb shell` joins them for the device's shell; the package is an `AppId`, and the
library is the one `cargo ndk -o` copied for the scene crate
(`the_scene_plugin_is_copied_into_the_application_on_the_named_device`).

### An Apple bundle's signature is planned before the compile

`build/apple_signing/` signs the iOS and macOS bundles as `[signing.apple]` asks (`identity`,
`team`, `ios_profile`, `macos_profile`, `deny_unknown_fields`). `identity.rs` holds the two values
`codesign` and the profile checks read, `Identity` (`-`, a SHA-1 hash or a common name that
cannot be read as a flag) and `TeamId`, refused when the file loads with the key named
(`an_identity_is_ad_hoc_a_hash_or_a_common_name`, `a_team_id_is_ten_capitals_and_digits`,
`an_identity_names_its_hash_or_its_team`, `the_apple_signing_table_is_checked_when_it_loads`).
Only the common name of a certificate the Developer website issues to the team (`Apple
Distribution`, `iPhone Distribution`, `Developer ID Application`) ends with the Team ID; a
development certificate's parentheses hold the Team Member ID of the person it was issued to, so
`Identity::named_team` reads no team from it (Apple's "Code Signing Identifiers Explained",
<https://developer.apple.com/forums/thread/811970>). A common name is resolved to the certificate
`codesign` signs with by `certificate_named` over what `security find-identity -v -p codesigning`
lists, by codesign(1)'s rule: contained in the common name, case-sensitive, an exact match before
a partial one, several refused (`the_keychain_identities_are_read_from_find_identity`,
`a_common_name_selects_one_certificate_as_codesign_does`).

Invariant: every refusal the project or the host decides is made before cargo compiles.
`Plan::resolve` (`plan.rs`) takes the table, the declarations, the host's ability to sign, the
reader of the profile file, its decoder, the keychain's identities and the clock as inputs, so
`every_refusal_is_made_before_the_compile`
states each case headless: a profile without an identity or a team, a team certificate's common
name naming another team (and a development one whose parentheses differ, accepted), a common name
the keychain holds no certificate or several under, a keychain that cannot be listed, a
certificate found by its common name that the profile does not list, an ad hoc device build, a device certificate without `ios_profile`, a Mac certificate without
`macos_profile` while the application declares associated domains, a missing, unreadable or
oversized profile file (one byte past 1 MiB), a profile path holding a directory or a FIFO, found
before anything is opened so a FIFO never blocks the build (`a_profile_is_read_to_one_byte_past_its_bound`), a
host without `codesign`, and what the decoded profile does not allow. `flui build` resolves the
plan right after reading `flui.toml` and before validating the toolchain
(`an_apple_signing_refusal_is_made_before_the_compile` holds that no `target` directory exists
after each refusal), and only where a bundle is staged: `flui build macos` off a Mac copies the
bare executable, resolves no plan and says it is not signed, as `--universal` does
(`a_mac_build_off_a_mac_signs_nothing_and_says_so`, `an_unbundled_mac_build_says_it_signs_nothing`).
A Simulator bundle is always signed ad hoc with no entitlement, a device or Mac bundle without an
identity is unsigned, and `Plan::remark` chooses what the build says of each
(`each_plan_says_what_it_signs`), the App ID prefix each domain's `apple-app-site-association`
names when the profile's is not the team among it.

The profile is read once: the bytes `security cms -D` decodes and `profile.rs` checks are the
ones the bundle embeds. `profile.rs` reads the plist and refuses one missing a key or of another
shape (`a_profile_missing_a_key_or_of_another_shape_is_malformed`), then checks, in the order a
person fixes them, the platform, the team, the SHA-1 of the certificate that signs (the one
`identity` names, or the one its common name selects in the keychain) against
`DeveloperCertificates`, the App ID (a trailing `*` matches a prefix), the expiry and each claimed
entitlement against the allowlist, naming the Associated Domains capability when that is the one
missing (`a_profile_signs_only_the_bundle_it_allows`,
`a_hash_identity_signs_only_with_a_profile_listing_its_certificate`,
`a_profile_expires_at_its_expiration_date`, `a_macos_profile_signs_a_mac_bundle`,
`the_first_defect_in_order_is_reported`, `an_absent_flag_allows_only_false`,
`a_profile_value_allows_by_its_type`). `entitlements.rs` renders the plist through the writer of
the bundles' `Info.plist` (XML, LF, no byte-order mark, keys in byte order): the App ID under the
profile's prefix, the team, the profile's own `get-task-allow` and `applinks:<domain>` per
declared domain (`the_ios_entitlements_match_their_golden`,
`the_macos_entitlements_take_the_macos_keys`). `codesign.rs` builds each argument list and finds
the nested code where Apple's "Placing content in a bundle" puts it, library code first, and on a
Mac the code inside each item before the item (a framework's `Versions/*/Frameworks`, `PlugIns`
and `Helpers`, a nested bundle's own places), at most `MAX_NESTING` levels, deeper code refused,
no symbolic link followed; an iOS item nests none ("a nested bundle, like an app extension, can't
include a framework"), and `flui_assets/` at an iOS bundle's root is no code place.
`--entitlements` goes only on the bundle; on a Mac with a certificate `--timestamp` goes on every
item and `--options runtime` on each main executable, not on library code, as the framework is
signed in Apple's "Creating distribution-signed code for the Mac"; nothing is signed with
`--deep`, then `--verify --deep --strict --verbose=2` (`a_device_bundle_is_signed_with_its_entitlements`,
`a_simulator_bundle_is_signed_ad_hoc`, `a_mac_bundle_takes_the_runtime_and_a_timestamp`,
`the_signature_is_verified_strictly`, `the_nested_code_is_found_where_a_bundle_places_it`,
`nested_code_is_found_inside_out_without_following_links`).

`Plan::sign` runs once the bundle is staged and before it is published: the profile is checked
again, its bytes written in before any signature seals the bundle, the nested code signed, then
the bundle, and each command runs through the packager's runner with absolute paths
(`signing_embeds_the_bytes_checked_and_signs_inside_out`,
`a_mac_bundle_embeds_its_profile_and_signs_its_nested_code`,
`a_plan_whose_profile_was_not_decoded_signs_nothing`, `an_ad_hoc_plan_signs_by_absolute_paths`).
These packagers build through `build/staging.rs`'s `Publication`, as the Linux ones do: a scratch
directory beside the output, with a lock file beside it that the build holds while it lives, every
tool run by one `ToolRunner` under a deadline, and a rename over the output after the verification,
so a failed or cancelled signature leaves the earlier bundle
(`a_mac_bundle_is_published_only_once_signed`,
`publication_rolls_back_and_retains_backup_when_rollback_fails`,
`cancelled_before_publication_preserves_destination`, `the_tool_runner_answers_fails_and_stops`).
The iOS packagers' worker is cancelled through a `CancelToken` when its future is dropped; the
macOS bundle is built on the command's own thread, which nothing drops, so it takes no token, and
Ctrl-C ends `flui` and the running tool together. A build killed between the two renames leaves no
output and the earlier one in its scratch: the next build of that output finds the scratch by its
unheld lock, puts the earlier output back when nothing is at the output path, says so, and removes
ended scratch directories, reporting one it cannot remove
(`the_next_build_puts_back_what_a_killed_one_left`, `a_scratch_that_cannot_be_removed_is_reported`).
An output that is a link is refused, and so is a file where a directory goes
(`a_link_or_a_file_at_the_output_is_refused`) or a directory where a package file does, which a single
rename replaces (`a_file_is_published_over_a_file_alone`), and the size of the staged output counts
links inside it (a framework's `Versions/Current`) without following them and refuses one that leaves
it (`the_size_walk_counts_files_and_refuses_a_link_out_of_the_output`). `--dry-run` prints
`Plan::describe` and returns before the compile, refused for any other target
(`a_dry_run_lists_the_commands_for_the_bundle_as_staged`,
`a_dry_run_prints_the_signing_plan_and_builds_nothing`,
`a_dry_run_is_refused_where_no_bundle_is_signed`). The `--json` result's `signing` is `signed`,
`ad-hoc` or `unsigned` for an Apple bundle (`the_json_result_says_how_a_package_was_signed`), and
`flui doctor --domains` reads the domains of the member the build selects, taking the build's own
`--package` and `--example` (`commands::build::UnitSelection`), and every member's, joined under
a warning, when nothing is named and no one binary is selectable
(`the_domains_checked_are_those_of_the_member_the_build_selects`,
`a_workspace_of_applications_is_checked_by_the_member_named_or_every_member`). It compares the
`apple-app-site-association` app IDs with the prefix `profile_app_id_prefix` reads through
`Plan::resolve`, as a dry run on this host resolves it (on a Mac, the profile's), and otherwise
with `[signing.apple] team`, each such check noting that the prefix was taken to be the team
(`a_plan_names_the_app_id_prefix_of_its_decoded_profile`,
`an_apple_association_names_the_team_flui_toml_signs_with`).

### Manifests declare what the linked crates declare

A crate states what it needs from the application's manifests in
`[package.metadata.flui.declares]` (ADR-0307): a `schema` version, then per-platform keys, and
under `features.<feature>` what a feature adds while it is enabled. `declarations.rs` joins the
tables of the crates the built artifact links, each with the features the build enables for it.

Invariant: a manifest declares nothing for code the artifact does not link. `cargo metadata`
resolves one graph for everything a workspace can build, so its features count what a
dev-dependency, a build script's dependency or a procedural macro's own copy of a crate turns on.
Every collection therefore takes the crates and their features from `declarations/linked.rs`,
which reads `cargo tree` over normal edges without procedural macros for the target, and takes
only the tables and the edges from `cargo metadata --filter-platform`
(`declarations_are_joined_over_the_graph_the_target_links`).

One entry, `Declarations::collect(Build, targets)`, serves the Android, iOS, macOS, Linux and MSIX
writers, the one-instance check and `flui doctor`. A `Build` is a directory, a `Selection` and
the features the build turns on. The selection is what the build compiles: a named member, an
example of one (which links its package's dev-dependencies), or cargo's default for the
directory, which is the package there and at a workspace's root its default member, whether the
root is virtual or a package itself (`the_default_selection_is_what_cargo_builds_there`). A build compiles one
application: the default selection at a root with several default members fails naming them,
because one application's manifests do not join another's declarations, and the package built
stays the application when a crate of its build depends on it
(`only_the_application_declares_the_links_it_opens`). A packager reads the member its build
compiled (`BuildArtifacts::package`), not the member's siblings
(`a_desktop_entry_registers_what_the_built_member_opens`,
`an_ios_bundle_reads_the_declarations_of_the_built_member`). Android builds `cargo ndk rustc
-p <package> --lib --crate-type cdylib`, naming the package whose manifest is in the project's
directory, since `cargo rustc` compiles exactly one target.
`flui run` selects the binary plain `cargo run` would run, as `flui build` selects a desktop
binary (a root package's default members; among several default members, the one `default-run`
when exactly one names one: `a_run_without_a_package_selects_the_binary_cargo_runs`), and names
it to every cargo command of the run, so the check reads the build that runs: plain `cargo run`
among several default members would turn on the features every member asks of a shared
dependency. The features the run builds with come from one function that gives both the cargo
commands and the check (`a_desktop_run_checks_what_it_builds`).

A crate is its `PackageId` from end to end. Cargo is asked for the compiled package by id, so a
dependency that carries the application's name is not mistaken for it
(`a_dependency_may_share_the_applications_name`). The listing is read with its depths: each line
resolves among the dependencies of the crate it is listed under, by name and version, and where
that crate depends on two packages of one name and version, by the source the package's id names
(a git reference encoded as cargo prints it, a sparse index with its `sparse+`). The depth cargo
prints ends at a `|` the format starts with, since a package name may start with a digit. A
registry cargo lists by its configured name is read back to its index as cargo reads it
(`CARGO_REGISTRIES_<NAME>_INDEX`, then the nearest cargo configuration file, the one without the
extension beside a `.cargo/config.toml` when both are there, up to the one in `$CARGO_HOME`, a
relative `CARGO_HOME` read against the directory cargo runs in); a name none of those configures stands for any registry's crate there
(`registries_are_read_from_the_nearest_configuration`). A line that names no package, or a listing that leaves out the compiled package, fails the
build instead of producing a smaller manifest (`a_listing_reads_back_as_each_crates_features`,
`a_fork_on_an_encoded_branch_keeps_its_features`).

`flui add` prints what the added crate declares for each platform whose manifests the build
writes, from that platform's build on any host: the Android permissions of the Android build (a
feature only it turns on included) and the Apple accessed APIs of the iOS build, never what a
feature only another platform's build or the application's tests turn on. It finds the crate by
the application's dependency edge, or the facade's, under the key the application names it by,
in each target's own graph, so a crate linked at one version for Android and another for iOS is
read at each (`add_links_a_capability_and_shows_its_registration`,
`add_reads_each_platforms_version_of_the_crate`).

The table is strict: an unknown key, a schema newer than the CLI reads, a feature the crate lacks
or a malformed value fails the build naming the crate
(`a_malformed_declaration_is_refused_by_crate`). The CLI holds nobody's needs as literals:
`flui-native` declares `VIBRATE` for its haptic patterns, and `flui-app`'s `http` feature declares
`INTERNET` for `HttpURLConnection`, which an application gets only with the facade's `http` on
(`the_manifest_declares_what_the_linked_crates_need`).

Android's `AndroidManifest.xml` is generated whole on every build (ADR-0307 §4) at
`<project>/platforms/android/app/src/main/AndroidManifest.xml`, where both packagers read it: FLUI's base
(`templates/android/AndroidManifest.xml`), the joined permissions, the label from `flui.toml` and
the application's `cdylib`. It is written only when it changed. A file there without the
generated-file header is refused untouched rather than overwritten
(`the_manifest_is_rewritten_only_when_flui_wrote_it`).

The base names `FluiActivity` with `hasCode`, `singleTop` and the back flag
(`the_base_names_flui_activity_with_the_code_it_needs`), whose comment says what the host does: it
registers its callback for Back only while the route tree handles it, so the root route's
back is the system's; a launch in another
application's task is forwarded to the application's own task (ADR-0366). Its class comes from the dex
`flui-native` declares (`android.dex`, schema 2), which the packager without Gradle stores in the
APK as `classes.dex` (then `classes2.dex`, … for further crates), and Gradle compiles the declared
sources (`android.java`) from `-Pflui.javaSources`, refusing a build script that does not read it
(`libraries_and_dex_files_are_appended_where_the_platform_reads_them`,
`gradle_compiles_the_java_sources_the_crates_declare`). No `javac` or `d8` runs on the SDK-tools
path. The library checks the classes' protocol before it starts (ADR-0255 decision 5). The R8
rules the crates declare (`android.proguard`; `flui-native` keeps `dev.flui.**`, which only native
code names) reach a Gradle release as `-Pflui.proguardFiles`, beside the app's own scaffolded
`proguard-rules.pro`, and a script that does not read them is refused
(`a_minified_release_keeps_what_the_crates_rules_keep`). The generated manifest and the
scaffolded script have goldens (`the_generated_manifest_matches_its_golden`,
`the_scaffolded_gradle_script_matches_its_golden`).

A content provider a crate ships (`android.providers`, schema 4: a class and an authority suffix,
checked in `declarations/provider.rs`) becomes a `<provider>` after `FluiActivity`, unexported and
granting URI permissions, under the authority `<application id>.<suffix>` (ADR-0377 §4): the
packager without Gradle writes `flui.toml`'s id, the package it links, and a Gradle build
`${applicationId}`, which Gradle replaces with the variant's id, an `applicationIdSuffix`
included; the provider serves under the authority Android attaches it with. One suffix with two
classes, or one class with two suffixes, is refused naming both crates
(`the_application_declares_the_providers_its_crates_ship`, `a_provider_authority_has_one_class`).

The iOS bundle's `PrivacyInfo.xcprivacy` lists the required-reason APIs the graph of the device or
simulator target declares (`apple.privacy.accessed-apis`), joined per category with the
application's own `<project>/platforms/ios/PrivacyInfo.xcprivacy`; tracking and collected data stay the
application's. Rust links statically, so no per-SDK privacy bundle exists and the application's
manifest carries the union. `flui-native` declares `systemUptime` (`35F9.1`) and file timestamps
(`C617.1`), `flui-assets` file timestamps (`ios_package::tests`).

What the application opens (schema 3: `url-schemes`, `associated-domains`, `file-types`, each
value checked in `declarations/opening.rs`) becomes `FluiActivity`'s intent filters, a verified
one for the domains' `https` links (`the_activity_filters_what_the_application_opens`), and the
keys both Apple bundles' `Info.plist` take from `build/apple_opening.rs`: `CFBundleURLTypes`, and
per file type a document type (ADR-0361). A type the system declares itself (`public.png`,
`com.adobe.pdf`: the table `APPLE_SYSTEM_TYPES` in `declarations/opening.rs`) is named by that
identifier and opened as an alternate viewer, never declared; a type the application crate
declares is exported as a uniform type under the bundle identifier that the bundle opens as its
owner; a type only a linked crate declares is imported under that identifier, opened as an
alternate viewer, and warned about (`a_bundle_registers_what_the_application_opens`,
`a_type_the_system_declares_is_opened_and_not_owned`). Joined across the targets of one build, as
across its crates, an extension keeps one MIME type
(`declarations_joined_across_targets_give_an_extension_one_type`). The macOS bundle's XML plist
is rendered whole from the same keys, every value escaped by the renderer
(`the_keys_render_as_xml_property_list_entries`); every name a generated XML file takes
(`[app] display_name`, a bundle name, a file type's name) is refused when it holds a character
XML cannot carry (`util::xml::is_xml_name_text`). Every package's version numbers come from one
rule, `AppVersion::package_numbers`: `CFBundleShortVersionString` is `major.minor.patch`, the
version as written is `versionName` and `FLUIVersion`, and the build number (`versionCode`,
`CFBundleVersion`) is `[app] build`, else derived, with a release build of a pre-release refused
without it; the derived code's limits are checked when `flui.toml` loads, so every packager takes
the same versions (`every_package_states_the_one_version`,
`a_release_of_a_pre_release_needs_a_build_number`,
`a_version_no_packager_takes_is_refused_when_read`). A bundle named from its directory takes the
version of the package the build compiled (`AppBundle::package_numbers`,
`the_macos_info_plist_states_the_application_version`). The macOS bundle decides its plist, and
makes every refusal, before it removes an earlier bundle. A library build for iOS is always
delivered as an XCFramework, whatever Xcode project the project's iOS directory holds
(`a_library_build_beside_an_xcode_project_is_delivered_as_a_framework`). `[app] name` is a
`ProjectName`, checked when `flui.toml` loads, so no generated Kotlin, XML, JSON or HTML file
receives a name that breaks out of its string; the shown name is `[app] display_name`
(`DisplayName`, free text that each writer escapes), used for `CFBundleDisplayName`, the desktop
entry's `Name`, the Android label and the web title. `[app] languages` is a `Languages`: at least
one tag, none twice, each of the three subtags Android, Apple and Windows agree on, in one case,
so every writer takes it as it is (`a_tag_the_systems_read_apart_is_refused`); the Android resource
that lists them is linked by the packager without Gradle and lies where Gradle packs it
(`build/android_locales.rs`). `[app] orientation` is an `AppOrientation`, one word for the activity's
`android:screenOrientation`, the iPhone's orientation list and the web manifest's `orientation`
(`orientation.rs`, ADR-0567 §3). The file is refused past `MAX_CONFIG_BYTES`
before it is decoded (`a_project_file_is_checked_when_it_loads`). Schemes and domains are the
application's own: a crate another crate of the build links by a normal or build edge is refused
when it declares them (`only_the_application_declares_the_links_it_opens`), since the run admits
what `#[flui::main]` reads from the crate it marks. A Linux build writes the desktop entry, the icon
and the shared-mime-info package beside the executable (`build/linux_desktop.rs`,
`a_linux_desktop_registers_what_the_application_opens`,
`the_entry_names_the_icon_the_theme_keeps`). The entry is written for every Linux
build (ADR-0351), named by what the window carries and naming it again as `StartupWMClass`: the
id `flui.toml` declares, else the executable's name in ASCII (`app_id::executable_class`, held to
`flui_foundation::executable_class`), so two examples keep two entries
(`the_entry_is_named_by_what_the_window_carries`). No build passes `FLUI_APP_ID` itself
(`DesktopBuilder::cargo_env`, `a_build_compiles_no_application_id_in_by_itself`): the id, and the
languages beside it, reach the application only from the cargo configuration every command writes from `flui.toml`, so one
application is compiled with one identity whatever command, target or example builds it.

`flui build windows --msix` (`build/msix/`) makes the package Windows installs, one module per
concept: the publisher, the identity, the manifest, the logos, the signing key and the tools. Its
project is the `flui.toml` of the directory the build runs in, the one whose cargo configuration
the build syncs and whose assets it packages (`project_at`,
`msix_reads_the_project_of_the_build_directory`). Its identity is `flui.toml`'s: `Name` is
`[app] id` with `_` as `-`, 3 to 50 of `A-Za-z0-9.-` and none of the strings the manifest schema
prohibits (a device name such as `con` alone or before a `.`, a trailing `.`, an `xn--` label, which
an id label `xn__` becomes), `Version` is `[app] version`'s
`major.minor.patch` and `[app] build` as the Revision, or `.0` without one, each part at most
65535, through `AppVersion::package_numbers` as every other packager's numbers, so a release build
of a pre-release without `[app] build` is refused (`the_package_version_follows_the_other_packagers`;
the Store takes only Revision 0). `ProcessorArchitecture` is the target's; `flui build windows`
builds `x86_64-pc-windows-msvc` alone, so the CLI makes x64 packages until that command takes
another target. `Publisher` is `[signing.windows] publisher`, a distinguished name in the manifest
schema's case-sensitive grammar, at most 8192 characters, its relative names in any order and none
multi-valued, with a `CN` of 1 to 256 characters, not only white space, among them (the first one,
which `PublisherDisplayName` shows), checked when the file loads
(`a_publisher_is_a_distinguished_name_with_a_common_name`,
`a_declared_publisher_reads_back_from_the_manifest`). Without one the package is a test package
published as `CN=<name>` with the organization ID Windows requires of an unsigned package
(`an_identity_msix_refuses_is_refused`), and the build says so before the compile
(`an_msix_test_package_is_announced_before_the_compile`) and in its `--json` result's `signing`,
which is `signed`, `unsigned` or `test-package` for an MSIX package
(`the_json_result_says_how_a_package_was_signed`). `msix::Plan::try_new` makes, before the
application compiles, every refusal the project or the host decides: the identity, the Windows
floor, the signing key, the packager and `signtool`, the logos, the assets, a URL scheme longer than
the 2048 characters of a protocol's name, and a directory at `<output>/msix` the build did not make; after
the compile only an executable whose name is not UTF-8, a tool's own failure, or the file
system's, remains (`the_plan_refuses_what_the_project_decides`,
`without_a_packager_the_plan_is_refused`, `an_msix_refusal_of_the_project_comes_before_the_compile`,
`an_executable_name_that_is_not_utf8_is_refused`). `AppxManifest.xml` names one full-trust
application with `runFullTrust`, installs from the higher of `[platforms.windows] min` and Windows 10
1809 (build 17763, the first to install MSIX itself; FLUI's own floor stays lower for the unpackaged
application; `a_package_installs_from_the_windows_floor_the_project_asks_for`), and declares each URL
scheme as a `uap:Protocol` (`a_protocol_name_is_at_most_2048_characters`) and each file type as a
`uap:FileTypeAssociation` named by its extension, which the declarations already keep to lower-case
letters and digits, one type per extension, with `desktop2:AllowSilentDefaultTakeOver`, so the
extension's default stays the user's as it does for the unpackaged registration
(`the_manifest_matches_its_golden`, `the_manifest_has_the_structure_the_packager_checks`).
`<output>/msix/` is the build's own, marked by `.flui-msix-layout`: a build replaces a marked
directory and refuses any other, which it keeps, and makes it under a temporary name with its
marker before moving it into place, so a build that stops leaves no unmarked directory there
(`a_leftover_temporary_layout_does_not_block_the_next_build`); `layout/` under it holds the
executable, the assets, the manifest and three logos, the project's
`platforms/windows/Assets/*.png` (each a PNG of at most 1 MiB, its whole 13-byte `IHDR` chunk
after the signature) where present and FLUI's defaults otherwise, a symbolic link to nothing
refused (`the_layout_holds_the_package_and_replaces_only_its_own`,
`a_project_logo_is_a_png_file`). A Windows host packs it with the SDK's `makeappx`, found on
`PATH` or in the highest SDK version under `%ProgramFiles(x86)%\Windows Kits\10\bin` for the
host's architecture (an arm64 host falls back to the x64 tools, which run emulated;
`makeappx_is_found_in_the_highest_windows_sdk`); any other host with `makemsix` on `PATH`
(`makemsix_on_path_packs_the_layout`); a packager that exits with success and writes no package
fails (`a_packager_that_writes_nothing_is_refused`). The package is packed and signed under a
temporary name in `<output>/msix/` and then moved over `<output>/<name>_<version>_<arch>.msix`, so
a tool that fails leaves the earlier package there (`a_failed_tool_keeps_the_earlier_package`,
`a_package_signtool_signed_is_reported_signed`). Only a Windows host signs, with `signtool` and
either the `.pfx` `[signing.windows] certificate` names, its password read from
`FLUI_WINDOWS_CERTIFICATE_PASSWORD` through the plan's environment and passed as `/p`, cut from
every message and from what the tool printed, or a certificate in the user's store by
`thumbprint` (`/sha1`), with `timestamp_url` as `/tr`
(`signtool_is_given_the_key_and_the_time_stamp`); a key named on another host is refused, since
an unrelated NSS tool there is also called `signtool`
(`the_signing_key_is_decided_before_the_build`). `flui doctor`'s `project.windows-identity`, for
a project whose `target_platforms` name Windows in any case, read from the file's TOML before it
loads whole, checks the package's identity and signing key as a release build resolves them,
not the packager, the logos, the assets or the declarations: each refusal is a failure in the text
the build prints (`MSIX: …`), an unset password, a key on a host other than Windows (a Windows job
signs) and a missing publisher are warnings, and a Windows project's `flui.toml` that does not
load is a failure with its cause (`doctor_reports_each_msix_refusal_of_a_windows_project`,
`doctor_warns_of_a_signing_key_off_windows`,
`doctor_warns_when_a_windows_project_names_no_publisher`).

`flui doctor` reads the same declarations for a manifest the CLI does not write
(`declarations/verify.rs`, `commands/doctor/project.rs`): the project's hand-written Android
manifest and each `--manifest` path, an `AndroidManifest.xml` or an XML `PrivacyInfo.xcprivacy` or
`Info.plist`, named by its root element and, for a property list, by whether it names a
`CFBundleIdentifier`. An Android manifest is read for its permissions and the intent filters of
what the application opens (a `VIEW` filter's MIME types, a `BROWSABLE` one's schemes, a verified
one's `https` hosts), an `Info.plist` for its `CFBundleURLTypes` schemes and the extensions its
document types open (`doctor_lists_what_a_manifest_lacks_of_what_the_application_opens`).
Each missing entry is listed with the crates that declare it and the
line to add, under the stable ids `project.declarations`, `project.android-manifest` and
`project.manifest`. The merger is not run: an Android file that is not Gradle's merged manifest
carries a note saying so (`doctor_lists_what_a_manifest_lacks_of_the_crates_declarations`).

`flui doctor --domains` (`commands/doctor/domains.rs`) fetches each associated domain's
`apple-app-site-association` and `assetlinks.json` with the client of `https.rs`: `ureq` over
rustls with the platform's verifier, the client a Linux host's HTTP capability runs (ADR-0280),
`https` only, no redirect, a 15-second deadline and 128 KiB. The fetch sits behind the `Fetch`
trait, so `each_associated_domain_is_checked_for_both_files` answers from a table without
a network, and `doctor_checks_the_associated_domains_only_when_asked` shows that nothing is
fetched without the flag.

`flui add <capability>` (`commands/add.rs`) links a capability crate: it enables the facade
feature that carries it (`toml_edit`, the file's formatting kept) or, without the facade, runs
`cargo add` from the FLUI checkout the app already depends on. It then reads the crate's
`[package.metadata.flui.capability] plugin` (`declarations/capability.rs`), the path of its
`Plugin + Default` type, and prints the registration line with what the crate declares. A change
whose crate states no plugin is undone with its lockfile
(`add_links_a_capability_and_shows_its_registration`).

### A release binary names no directory of the build machine

rustc writes the path of each source file a panic can name into the binary, absolute for a
registry crate, a path dependency outside the workspace and a generated file in the target or
build directory. A release build of `flui build`, on every platform it builds, gives cargo
`--config profile.release.trim-paths="object"` (`build/rustflags.rs`), which wins over the
project's manifest: a registry crate's file reads `/cargo/registry/<id>/<name>-<version>/…`, a
path dependency's outside the workspace `/cargo/deps/<name>-<version>/…` and a generated file's
`/cargo/build-dir/…`. The scope is `object` so that a compiler message still names a file an
editor can open. A debug build keeps the full paths, and so does the scene plugin `flui run`
builds for an Android device, which ships in no package. A release binary of a fixture with a
path dependency elsewhere on the machine and a file it generates in a separate build directory
holds no directory of the fixture
(`a_release_binary_names_no_directory_of_the_build_machine`).

A build that adds rustflags of its own (`--pgo`, the development image of `flui run`) joins them
to the author's in the one source cargo reads them from
(`CARGO_ENCODED_RUSTFLAGS`, then `RUSTFLAGS`, then the target's tables in the cargo
configuration, `cfg(…)` keys matched against `rustc --print cfg`, then `build.rustflags`), so a
project's linker and CPU flags stay. The configuration is read as cargo layers it, each file's
`include`s too (`build/toolchain/cargo_config.rs`, which the registry lookup of linked declarations
reads as well); a value given as a string, which cargo will not merge with a `--config` array, is
read and passed whole in `CARGO_ENCODED_RUSTFLAGS` (`the_rustflags_source_is_the_one_cargo_reads`,
`added_flags_join_the_authors`).

### A build learns from the tests

`flui build <desktop> --release --pgo` builds the application twice (`commands/build/training.rs`): its
tests, which count which way the code goes while they run, and then the application, which the compiler
optimizes by those counts (`build/guide.rs`). FLUI's CPU time in a frame is spread over hundreds of
functions with no hot one among them, which is what this optimization is for.

Measured on the acceptance application's dashboard, headless on four cores, the median of a program with a
profile against the same build without one. The profile comes from a build of other features, as tests are,
and is of starting, changing pages, scrolling and
hovering at 300 rows; the operations marked with a star are not in it.

| Operation | Without | With |
|---|---|---|
| Start, 3000 rows | 160 ms | 135 ms |
| Change the page, 300 rows | 11.1 ms | 8.9 ms |
| Search, 3000 rows* | 101 ms | 85 ms |
| Filter, 3000 rows* | 30 ms | 25 ms |
| Resize the window, 3000 rows* | 38 ms | 30 ms |
| Scroll by a notch, 3000 rows | 5.4 ms | 4.5 ms |
| Type a character* | 0.20 ms | 0.14 ms |

In a window the gain is smaller, because the renderer and the driver's share of the main thread learn
nothing from tests without a window. An application of `flui create` that shows this dashboard, with one
test that changes pages and scrolls, on Xvfb with a software Vulkan driver: a click from page to page takes
47.3 ms of the main thread's time without a profile and 43.6 ms with one at 300 rows, 197 ms and 171 ms
at 3000. Its release build takes 10 minutes there from nothing, `--pgo` about twice as long, and the
executable grows from 29.4 to 31.3 MB.

- **The tests are the training.** They are what a project has that opens its screens and uses them
  without a window, and the same way each time. `flui test` runs them (`commands/test/training.rs`),
  so a failure is told as there, and it ends the build: a profile of an application that does not work
  is of the wrong way. A script against a window would count the renderer too, and needs a display and
  a script to maintain; a profile FLUI ships would need no training, and fits only the compiler and
  the source it was taken with. Sampling (AutoFDO) needs no second build, but is unstable in rustc.
- **A crate is known by its package.** A profile finds a function by its symbol, and a symbol holds what
  cargo has the compiler tell the crate by, the features of the crate and of all it depends on among
  it. The tests link FLUI with the feature `testing`, so by cargo's names no function they ran would be
  the application's: the second build takes its time, warns of nothing and gains nothing. `flui`
  therefore stands in for the compiler in both builds (`compiler_stand_in.rs`) and tells it each crate
  by its package's name, version and directory. The compiler itself tells a library from a program
  of one name, so a library's own tests may link it. Crates that run while cargo builds keep cargo's
  names. `trained_is_what_the_application_shares_with_its_tests` holds this.
- **The rest of the two builds is alike** where it changes the code that is counted: the features of
  the build mode, `codegen-units = 1` and the rustflags. The link's optimization is not, and is off for
  the tests.
- **A function no test ran is optimized as without a profile**, since `llvm-profdata merge --sparse`
  leaves it out rather than calls it cold. The renderer, which no headless test runs, stays as fast as it
  was. Keeping the zeros gave the same times within the noise.
- **A profile's file is named by what it holds.** Cargo does not look into a file a flag names, so a
  new profile under the old name would leave every crate as it was built.

### Local source dependencies are explicit Cargo paths

`flui create NAME --local` selects the current working directory as the source
checkout. `--local=PATH` selects another checkout. The path belongs to the source
framework; the independent `--path` option chooses the application's destination.
Using `=` for an explicit source preserves the unambiguous positional name in
`flui create --local NAME`.

All templates use the same validated dependency source. Resolve the source to
an absolute path and validate its required manifests before writing a project.
TOML serialization handles path escaping; paths that cannot be represented in a
UTF-8 Cargo manifest are errors rather than silently altered filenames.

The paths are absolute Cargo path dependencies, so the generated application
can sit anywhere; fixed `../../crates` paths coupled its location to the
framework checkout. A compiled-in developer path or implicit global SDK
discovery would make an installed CLI depend on hidden machine state, and an
explicit local path is predictable for developers and agents.

The tradeoff is deliberate: moving the generated application is supported,
while moving the source checkout requires updating the dependency paths.
Without `--local` the dependency is the repository at the git tag of the CLI's own
release, or at `main` for a CLI built between releases, whose tag does not exist
(`git_reference` in `templates/source.rs`,
`a_project_without_a_local_checkout_depends_on_the_repository_at_the_clis_version`),
until the framework is on crates.io and the registry version replaces it
(`FRAMEWORK_ON_CRATES_IO`).
CLI integration tests cover external destinations and compile all three template
shapes; source-validation failures must leave no partially created application.

### Applications depend on the facade

Every application template declares only `flui` as a framework dependency.
Generated imports use its public prelude and modules. A local facade
dependency points at the checkout root; internal crate directories stay an
implementation detail. The root package and required source manifests are still
validated before output creation.

No template names the official package `flui-hot-reload`: the facade names no
official package (ADR-0311 §6), and an application reloads as images that
`flui run` builds with a development launcher of its own, which names the
package (ADR-0394).

Template integration tests assert exact framework dependency names, local root
paths and the facade's features, then compile every shape outside the
repository.

### Default counter state and interaction

The counter template's root is `CounterView`, a `StatefulView` whose
`create_state` creates the count as a signal (`ctx.signal(0)`), so the state is
born bound to its element. The Increment button's `on_pressed` callback updates
the signal, which rebuilds the element that read it in `build`; `build` only
describes the current count, and there is no message type.

The generated tests (`GENERATED_COUNTER_TESTS` in `tests/cli_create.rs`) drive
the view with `flui::testing::Tester`, locate widgets with its `find` and
check them with its matchers (`t.expect(&find::text("1"), exists())`). Two are
scenarios over any connection, listed by `flui::testing::scenarios!` with the
root they mount and a 480 by 320 window, so each runs as the headless test
`tests::headless::<scenario>` and the list's `each` visits them over another
connection: `counter_increments` taps `find::button("Increment")` and checks the
text from 0 to 1 to 2, and `counter_content_is_centred` measures the content.
`each_app_owns_its_state` mounts two testers and checks that the second starts
at 0, so it stays a plain `#[test]`.
The external CLI regression runs `cargo test --lib` in the generated project and
requires each named test to pass and the passed count to equal that list. The
sole framework dependency remains `flui`; its `testing` feature is enabled only
in `[dev-dependencies]`, and a normal build's dependency graph excludes
`flui-testing`.


### Run admission uses Cargo package identity

`flui run` asks `cargo metadata --no-deps --format-version 1` for the current
manifest and selects that package by canonical manifest path. Cargo resolves
renamed dependencies and workspace inheritance; a normal declaration of `flui`
identifies an application. Legacy `flui-app` and `flui-widgets` declarations
remain accepted. Comments, similarly named packages, dev/build dependencies and
unrelated workspace members cannot admit a project. A virtual workspace root
needs an application package directory. Metadata is declaration evidence;
Cargo's subsequent run still determines whether the selected application builds
and executes.

Integration fixtures use real Cargo metadata and marker-printing binaries with
minimal local dependency identities. They verify admission and execution without
opening a window; they do not substitute for the generated application's own
interaction regression or live platform verification.

### `flui run --agent`, `flui mcp`, `flui drive`, `flui record` and `flui perf record` share a session file and a contract crate

The commands meet at the app's driver agent (ADR-0239) through a small
credentials file, `target/flui-agent.json` (`CARGO_TARGET_DIR` honoured), and
the contract crate `flui-protocol`: the launch variables and the shortest token
(`launch`), the hello, the method names and each method's parameter type.

- **Launch.** `flui run --agent` is admitted on this desktop, on an Android
  device and in a browser with a remote protocol of its own. A debug
  build needs nothing of the application; a profile other than `dev` (whose
  debug assertions it cannot be sure of) builds with the `driver` feature of
  the `flui` facade, or of `flui-app` for an app that names the runtime crate,
  read from the same Cargo metadata that admits the project; a package with
  neither is refused. It creates a `Session`: a `0700` temp directory holding
  the socket (a pipe name on Windows), `MIN_TOKEN_LEN` random bytes as hex for
  the token, and the session file staged in a fresh `create_new` sibling (`0600`
  on Unix, a protected current-user DACL on Windows) and removed with the session
  unless a newer run replaced it. Every cargo command of the run gets the same
  feature, or cargo would build twice. The token is in the app's
  environment and the file, never in the `--json` stream. Each process the run
  starts finds the endpoint clear (`Session::next_run`) and draws an epoch of its
  own, by which the handles of one are told from the next's (ADR-0502). On Unix a client takes the
  file only where its own
  user or the superuser owns it (`agent::read_own`), since whoever wrote it names
  the endpoint a client tells its token to, and tells the token only to an endpoint
  its own user serves (`flui-driver`'s `connect_local`, by the peer the kernel names):
  a killed run leaves a file whose directory under `/tmp` another user can make
  again. A forwarded port names no peer, so the file of a run that has ended is
  refused for one. On Windows neither is asked
  ([gap](../../docs/gaps.md#on-windows-a-session-file-is-read-whoever-wrote-it)).
- **Android.** The app binds the abstract socket `@flui-agent-<hex>` (ADR-0288
  §6), which only the device reaches, so the session holds an
  `adb forward tcp:0 localabstract:<name>` and the file names that loopback
  port (`Endpoint::Forwarded`) where a desktop session names the app's own
  endpoint (`Endpoint::Local`). `am start` hands the app the endpoint and the token
  as the intent's string extras; `adb`'s connections arrive as the
  shell's user, which the app admits. The forward is removed with the session,
  after the app is stopped. A release build gets the `driver` feature through
  `cargo ndk`. The token stays out of every rendered `adb` command.
- **Browser.** A page has no socket, so the command reaches it for the client
  (ADR-0288 §6): it starts the browser itself (`agent::browser::launch`, a
  profile of its own) and reaches a Chromium on Linux and macOS over two pipes
  only it holds (`--remote-debugging-pipe`, `browser::pipe`): a debugging port
  lets whatever finds it on the machine drive the browser. The browser reads
  them as descriptors 3 and 4, where `/bin/sh` moves the stdin and stdout
  `std::process` hands it, and ends itself once they close, however the command
  ended. Firefox, which has no pipes and takes one session, and a Chromium on
  Windows ([gap](../../docs/gaps.md#a-chromium-on-windows-listens-on-a-debugging-port))
  listen on a loopback port they pick (`--remote-debugging-port=0`), the
  WebSocket read off their stderr. The command drives one tab through a
  `BrowserLink`, the five things the relay
  asks of a tab: install a preload and load a URL, call a function that gets a
  report function last and keep what it returns, call a function on what was
  kept, release what was kept, and read the tab's events. A call waits for its
  answer until the deadline the relay gives it: a command's timeout for a
  connect call, a few hundred milliseconds for the relay's upkeep, since the
  relay's one thread serves no client while it waits. A command's answer that
  comes after the command gave up waiting is kept by the socket (a bounded
  number), and the link releases what it holds in the page before it reads the
  tab's next event, as far as that read's deadline allows. Each browser is spoken to in the protocol it
  has without a driver: WebDriver BiDi in Firefox (`bidi`, the report function
  is a channel), the DevTools protocol in the Chromium family (`cdp`, a
  binding); the session and the relay never see which. Both report a
  navigation once its document commits (`browsingContext.navigationCommitted`,
  `Page.frameNavigated`), so a Firefox older than `bidi::MIN_FIREFOX`, which
  reports no commit, is refused at `session.new`. The tab goes where its page
  sends it, so both what the preload installs and what a connect call opens are
  bound to the origin the app is served at (`PageOrigin`): the preload installs
  `PAGE_LAUNCH_GLOBAL` in top-level documents of that origin alone, so every
  reload is given the launch again and another site never holds the token, and a
  connect call finds no export in another site's document, whatever it defines.
  Over the DevTools protocol the report function is a global of every frame and
  of every site the tab shows, so a report counts only from the execution context
  the browser made for the app's origin in the top frame, checked as the event
  arrives: another site can neither answer a client nor fill the queue. What any
  page writes does not end the link: half a surrogate pair in a string is read as
  U+FFFD (`flui_driver::browser::parse`), and a pipe's message longer than one may be is
  skipped; over a WebSocket such a message ends the link, since `tungstenite` reads
  nothing after it. A document the
  browser brings back from its cache would come with connections the relay ended,
  so that cache is off. The relay (`agent::browser::relay`) serves the session's
  usual local endpoint on one polling thread, holding at most `MAX_CLIENTS`
  connections at once and closing any connection past that bound as it connects,
  and carries each client to a
  connection of the export the launch names, its lines queued until the export
  appears. What the relay holds of each connection in the page is one state per
  client (`relay::Page`), and letting a client go does what that state says: a
  connection open in the page is closed there and released, and one the page
  ended is released once its client has been written what the page sent before
  the end, a reload included. A connect call the page did not answer in time
  closes its client at once and leaves an abandon owed to the page
  (`relay::Abandons`): every ID owed is abandoned in one call, which marks each
  abandoned first, so a call the page has not run yet opens nothing, and then
  closes each connection the page opened late, one close that throws skipping
  none of the others. A newly owed ID is tried at once; each ID keeps its own
  count of tries and is given up after a bounded number, on a backoff that
  doubles; the IDs owed are bounded, the oldest going first; a reload drops
  them, each having had a try sent before it; and the relay tries them once more
  when it stops. A reload closes the clients whose
  connections went with the document, and closes those connections in the page
  all the same, in case one belongs to the next document. A line the page
  refuses leaves its connection ended when the page's end follows in the same
  events, and closes it otherwise; closing a connection the page already ended
  does nothing there. `flui mcp` does not change. The relay and
  `flui run`'s own endpoint (`agent::supervisor`, `app.reload`, `app.process`, `app.explore`, `app.check`) poll their
  clients through `flui_protocol::endpoint::PolledStream` (`agent::listener::polled`),
  the one rule the app's agent and the driver read and write a local endpoint
  by on Windows as on Unix. The WebSocket is
  `tungstenite`'s handshake and framing over a loopback `TcpStream`, no TLS.
  Safari is refused ([The driver agent cannot reach a page in Safari](../../docs/gaps.md#the-driver-agent-cannot-reach-a-page-in-safari)).
- **Serve.** `flui mcp` (`commands::mcp`) serves `flui_driver::mcp` on stdio (ADR-0421
  §7 to §10). The tools, their schemas and the connections are the driver's
  ([its `ARCHITECTURE.md`](../flui-driver/ARCHITECTURE.md)); the command turns its flags
  into the `Grant` of what a model may call and is the server's `Host`: it reads the
  session file at every connection, because the app moves when `flui run` restarts it, and
  asks the run for `app.reload`, `app.process`, `app.explore` and `app.check` (`agent::run`, which `flui drive`
  shares). With `--traces` it says on stderr where the trace of a closed connection is, which
  `flui drive trace` reads as it does a drive session's.
- **Drive.** `flui drive <group> <member>` (`commands::drive`) makes one call and exits.
  Its commands are `flui_protocol::for_each_method!`'s rows (`drive::row`) and
  its flags the properties of each row's parameter schema, walked by
  `flui_driver::rows::schema` and written by `drive::flag`, so a method or a field added to
  the contract is a command or a flag with no code here
  (`every_method_is_a_command_clap_accepts`,
  `every_parameter_of_every_method_has_a_flag`). What a flag holds becomes the
  protocol's own JSON, checked by the row's parameter type before a connection is
  opened; a locator, a point and a rectangle have a short form (`drive::notation`),
  every other value is JSON in place or from a file no longer than a call may be. The connection is
  `flui_driver::Driver`'s: `Driver::observe` for a row an
  observer may call, `Driver::attach` for the rest. A call that would only set,
  make or release a hold is refused before it is sent, since the hold ends with
  the connection (ADR-0421 §7), unless a drive session keeps one. `flui_driver::rows::unmet` reads each answer as its
  method's output type and says whether the check it answers passed; one it cannot read
  passes nothing. Elements are printed as the driver writes them (`Row::text`), with no budget. A Ctrl-C
  withdraws the call (`interrupt::for_calls`, `Driver::interruptible`, ADR-0421 §4); the command says
  whether it had begun and exits 130, also when the answer crossed it.
  A row whose output is a `Screenshot` takes `-o`, the file its pixels go to as a PNG, and no other
  row does; the browser relay writes the page's base64 as the frame it spells.
- **Drive session.** `flui drive session start` (`agent::drive_session`) keeps one driver's
  connection, whose leases hold what the commands leave (ADR-0421 §7), and serves an endpoint named
  by `flui-agent.drive.json` beside the session file. A thread owns the `Driver` and makes the calls
  one after another; a call whose client went before its turn is not made
  (`a_drive_session_serves_eight_clients_with_its_token_one_request_at_a_time`), nor is one whose
  turn has not come when the session ends (`an_interrupted_drive_session_makes_no_call_that_waited`).
  Each call is made under the `Interrupt` of its own `Answering`, which the endpoint raises when its
  client withdraws it or goes, or when the session ends, so a client that is killed leaves no press to
  come (`a_drive_session_withdraws_the_call_of_a_client_that_went`).
  The hello it answers with is the app's with what its driver composes added, so a command's own
  `Driver` speaks to it as to an app, and waits as long as its turn takes. The session is the file's
  one writer and remover and holds the lock on `flui-agent.drive.lock` for as long as it lives, which
  the operating system frees with the process, so a command knows by the lock alone whether a session
  lives (`a_drive_session_keeps_its_file_for_as_long_as_it_lives`), and by the app the file names
  whether it is one over its app
  (`a_session_over_the_app_of_an_earlier_run_takes_no_call_for_a_later_one`). A call that asks for
  events is refused, by the command and by the session, since nobody would read them.
- **A session's trace.** `flui drive session start --trace` has the session's `Driver` keep a trace
  (ADR-0241) of the calls it makes for the commands. The thread that makes the calls ends it, after
  the last of them and before the app's connection closes, whichever way the session ends
  (`Calls::end_trace`): an interrupted session withdraws the call under way, which an app that serves
  answers within a moment, and says that the trace is cut short only when it is not done two seconds
  later. `flui drive trace codegen`, `trace replay` and `trace show`
  (`commands::drive::trace`) are readers of `flui_driver::trace` and hold no rule of their own
  but these: a test's file is never written over, a replay is refused while a session drives
  the app, whose holds are not the trace's, and what a trace holds reaches a terminal with its control
  characters escaped, since it may come from elsewhere.
- **Served endpoints.** The run endpoint and a drive session are one server (`agent::serving`) with
  two `Answers`: it owns the greeting, the token, the bound on clients and on what one leaves unread,
  the check of the run a request names, and the payload behind an answer. A call is answered at once
  or handed on, and one that is handed on is settled once: whoever has it begins it, or the endpoint
  lets it go because its client went or withdrew it or the endpoint ends, and says that it did not run
  (`a_call_that_is_let_go_is_not_made_and_one_that_is_made_is_not_let_go`). One begun is told that
  nobody waits for it, and its client is answered within `WITHDRAWN_WAIT` (half a second) whether or
  not it is done: a reload is not, and goes on. A `cancel` naming a request of another client, or one
  answered already, is passed over. One begun and left unanswered is `timeout` to a client that
  withdrew it and `shutting_down` to one that waits, with `may_have_run` where the call does not
  repeat. It polls every 10 ms, and every half millisecond while a client is talking to it, so a
  command through a session takes about 2 ms more than one without.
- **Record.** `flui record` (`agent::record`) connects in the `observer` role
  (ADR-0288 §8), so it records beside the driver `flui mcp` is, and asks
  `recording.start` for the input layer (§11). The answer's header and every row
  of the `recording.row` events then go to the file as the input recording's JSON
  Lines, each line flushed as it is written, so a recording cut off keeps
  what arrived. The rows are written by the connection's sink
  (`Driver::observe_events`, ADR-0421 §8) on the thread that reads them, so a
  slow disk slows the reading and none waits where it could be dropped; one the
  sink hears before the command has read the header waits for it. Ctrl-C (the
  flag `flui run` listens with) or the app's own `end` row ends the wait, and
  `recording.stop` then answers what the recording came to, the rows admitted
  before the stop and the `end` row being written before the command has the
  answer. A recording whose `end` row never came fails the command. With
  `--native <dir>` it asks for the native layer too, and each stream's
  `recording.native_line` lines go to `flui_driver::trace::native::NativeFiles` (the writer a
  driver's trace shares): the rows to a part file
  as they arrive, flushed line by line, and at the end `<n>.jsonl`, its header
  naming every device the rows read (a stream's header names none, its
  devices being known only once its rows are), then `index.json`. The part
  files are written whichever way the recording ended, so a cut-off one keeps
  its native rows as well.
- **Check.** `flui check` (`commands::check`) builds the app as `flui drive explore` does and
  runs a `flui_driver::Explore` over it whose `see_each_step` shows `commands::check` each step
  the run goes on from. After one the app was waited for it closes the `perf.start` span on the
  window that span was opened on, reads `audit.screen` and opens the next span; a hurried step
  leaves the span open, so its frames go to the step after it. The runs that shorten a failure
  are not shown to it, so no step is counted twice. `commands::check::report` owns the score and
  the wording: the four parts, their weights and the bounds of the speed part are constants at
  its top.
  The memory part comes from `Explore::repeating_for`, which goes each way back to a state again
  and again and reads `app.memory` after each. The build turns on the facade's `heap-count`
  feature for it (`commands::run::built_app::Heap`), and is made again without it where the
  compiler says the application has a global allocator of its own.
  `commands::check::against` keeps a report and reads one back; what is new fails the check there.
  `app.check` is the same search, asked of a run (`commands::check::served`): its answer is
  `flui_protocol::check::CheckReport`, made from the report, and the run holds each check against the last
  that was asked for alike and was not worse than its own measure (`served::Baselines`). `agent::explorer` makes one check or
  exploration at a time and refuses another as `busy`.
- **Perf.** `flui perf record` (`commands::perf::record`) and `flui perf views`
  (`commands::perf::views`) connect as an observer too, start a `perf.start` span on
  the window, and ask `perf.stop` once their standard input gives a line or ends
  (`commands::perf::span`). `record` asks for no views, and the report goes,
  unchanged, into one `FrameTimes` line appended to the records file.
  `views` prints the views that built, one line per type and place of creation, or
  with `--json` one `perf.views` event.
  `flui perf trend` (`commands::perf::trend`) reads such files and judges each
  record's 90th-percentile frame time against the 95th percentile of the same
  scenario's and platform's last 30 earlier runs (ADR-0396 §4). It reads no
  connection, bounds each file and the number of history files (`MAX_FILE_BYTES`,
  `MAX_HISTORY_FILES` in `commands::perf`), and
  leaves out a history file it cannot read whole, naming it, while the others
  still count.
- **Tests.** The server is tested in `flui-driver`; `the_flags_of_mcp_say_which_tools_it_lists`
  pins the flags;
  `an_agent_reads_and_taps_the_app_run_with_agent_through_mcp` runs
  `flui run --agent`, `flui mcp` and a fixture app end to end, and
  `an_optimized_agent_build_turns_on_the_driver_feature_and_a_debug_one_needs_none`
  the feature rule (Unix; the Windows pipe is covered by `flui-app`'s agent
  tests and not yet by a CLI run).
  `mcp_reaches_an_android_app_through_its_forwarded_port` drives `flui mcp`
  over a forwarded port, and
  `an_android_session_forwards_a_port_to_a_fresh_abstract_socket_and_removes_it`
  pins the `adb` calls and the intent extras with an `adb` that logs them.
  `agent::browser::tests` run the relay against a tab of the test's own, and
  both dialects end to end against a real browser (a page standing in for the
  app, its launch, a connection, a reload): Chromium and Firefox where one is
  installed, which CI's Linux image has. `cli_record` runs `flui record`
  against a stand-in agent: a recording the app ends, one Ctrl-C stops, one cut
  off, one refused, and one holding the native layer, whose streams are
  written with the devices their rows read (Unix). `cli_drive` runs `flui drive` against
  the same stand-in: the role each command connects in, the line it sends, and the exit
  code of an answer, a refusal and a wait that ran out (Unix).

### `flui create` writes the agent files; `flui analyze` lints skills

`flui create` writes `AGENTS.md`, `CLAUDE.md`, the skills under `src/templates/skills/`
(compiled in) and an application's `.mcp.json`. `skills.rs` lints any `SKILL.md` against the
Agent Skills format, and `flui analyze` runs it over the skill directories at the root of the
workspace `cargo locate-project --workspace` names, before clippy. Its YAML front matter is
read by `serde-saphyr` with the `deserialize` feature alone: a parser with input budgets
(aliases, depth, size), where a hand-written reader would accept a subset of YAML that agents
do not. The walk does not follow a link to a directory, so a cycle ends; a link target is
checked with its links followed, so a skill that links through one out of its directory is
caught.

`dependency_skills.rs` reaches the skills a FLUI dependency ships under `skills/`: `flui skills
sync` copies each into `.agents/skills` from `cargo metadata`'s resolve, and `flui analyze`
compares each copy with what the sync would write now. `Copy::of` is the one owner of what a copy
holds (the files, the `name` renamed where the directory is, the `.flui-dependency` marker), so the
comparison is byte for byte and catches a path dependency changed under one version. A copy is a
directory, not a link: a link into the registry names the version and needs a privilege on
Windows. A package's files are bounded in count and bytes before any is copied, and a directory
without the marker is the application's and is never replaced or removed.

### Native iOS selection and launch

`build ios` means a native executable application; `--lib` opts into static-library
XCFramework delivery. Exact simulator UDIDs are resolved before Cargo. The app is built
for one architecture the booted device's `SIMULATOR_ARCHS` lists and its runtime's
`supportedArchitectures`, where it names them, supports: the Mac's own first, since a device
that runs Intel code too lists both (`a_simulator_that_runs_two_architectures_gets_the_macs_own`).
There is no host-run fallback.
Commands have deadlines and drain both output streams. Install and launch use
the validated bundle's identity and selected UDID, without shutting down devices.
A run launches the app and leaves it; with `--agent` it stays attached
(`simctl launch --console`), since the session's socket and token go when the command does. Ctrl-C
and `SIGTERM` are held for the whole run, the build included, so the session's files go with it,
and they alone end the app by its bundle identifier: after an exit of its own the identifier may
name the copy another run started
(`a_stopped_run_ends_its_app_and_an_app_that_ended_by_itself_leaves_the_next_copy_alone`).
The unavailable-device integration test guards against accidental host execution;
SDK-required build-pipeline tests (`src/build/tests/`) verify actual application bundle delivery.

### What App Store Connect reads is written without an Xcode project

`xcodebuild archive` and `-exportArchive` would write the archive, the icon and the SDK keys, and
need a project FLUI does not have; a generated one is a second statement of everything `flui.toml`
says. The bundle asks the tools under them instead. `actool` compiles the one PNG of `[app] icon`
into `Assets.car` and states the `Info.plist` keys that name it (`build/apple_assets.rs`); a catalog it
only warns about compiles to nothing, so the build is refused unless both the catalog and the keys
are there (`a_catalog_that_compiled_no_icon_is_refused`). `xcrun`, `xcodebuild` and `sw_vers` name
the SDK, the Xcode and the Mac, written under the keys Xcode uses, into a device bundle alone
(`build/ios_sdk.rs`). The `.ipa` is the published bundle in a ZIP, its permissions and links kept,
moved over an earlier one only when whole (`build/ipa.rs`,
`the_archive_holds_the_bundle_as_it_was_signed`). `store-packages.yml` builds one on a Mac and reads
it back with Apple's own tools (`an_ios_release_is_archived_with_what_app_store_connect_reads`).

The icon is one file for the application, not one per platform: it is checked once
(`build/app_icon.rs`) for the strictest reader, the App Store, which wants 1024 pixels and no alpha
channel, and every smaller size scales down from it: the web page has four (a tab, an iPhone, and the
two of an installed page), an Android package five, one for each density, in an adaptive icon whose
layers stay around the picture in the colour of its edge (`build/android_icon.rs`), and a Linux
package three
(`the_entry_names_the_icon_the_theme_keeps`), averaged in linear light
(`a_smaller_icon_keeps_the_light_of_the_whole_one`).

`[app] launch_color` is the colour behind the application until its first frame, one for both modes or one
for each (`src/launch_color.rs`). Android takes it as the window's and the splash screen's background
(`build/android_theme.rs`), iOS as a colour of the catalog that `UILaunchScreen` names, which
`flui-native` gives the window too, so that the launch screen seems to stay, and a page in the rules
after its stylesheet's own (`web_page::stylesheet`). What the system or the page writes over it is dark
or light as the colour needs, not as the mode says: an application that is always dark starts with
light marks on a light phone. A name CSS alone knows or a transparent colour is refused, since no form
but `#rrggbb` means the same in all three.

### The two Linux packages are one tree, laid out here and packed by each format's tool

`flui build linux --appimage` and `--flatpak` (`build/linux_package.rs`) share the tree the desktop
reads: the executable and its assets in `bin`, the entry and the icon in `share`, as
`linux_desktop.rs` stages them for an unpackaged build. An AppImage has it under `usr` with the entry
and the icon again at its root; `AppRun` is a link to the executable rather than a script, so the
process looks for its assets beside itself
(`an_appimage_starts_the_executable_its_assets_are_beside`). A Flatpak has it under `files`, beside a
`metadata` file. `flatpak-builder` would compile the application inside the SDK from a manifest that
states the build a second time, so its three last steps are run instead: `build-finish`,
`build-export` and `build-bundle`.

The sandbox opens for a window and the GPU and nothing else. A project widens it by name in
`[linux] flatpak_permissions`, and only an option of `build-finish` that changes the sandbox is
taken, so none replaces the command or the runtime FLUI states
(`a_permission_is_an_option_that_changes_the_sandbox`,
`a_flatpak_asks_for_a_window_and_what_the_project_names`). The values an option takes grow with each
release of `flatpak`, so no list of them is kept here: the host's `flatpak` finishes an empty build
directory with the project's permissions before the compile. The menu sections have no such tool on
every host, so the registry's names stand in `build/linux_categories.rs`
(`categories_are_registered_and_name_a_main_one`): `appimagetool` makes nothing of an entry with an
unregistered one. The runtime branch is a constant: Flathub keeps one for two years, and the next
replaces it here.

An id, an icon, a tool or a runtime file that is missing, and an output that is a link or a
directory, are refused before the compile too
(`a_package_no_tool_would_make_is_refused_before_the_build`,
`an_output_no_package_may_replace_is_refused_before_the_build`). Each package is made in the scratch of
a `Publication` and all are made before one is published
(`a_format_that_fails_leaves_every_earlier_package`), under a deadline of an hour, since a packer
compresses the whole application. `store-packages.yml` starts both packages of a release and presses
the application in them (`a_linux_release_runs_as_an_appimage_and_as_a_flatpak`).

### An upload speaks the store's API; a notarisation runs Apple's tools

`flui upload ios` (`app_store/`) could run Apple's uploader: `altool` needs a Mac, Transporter a Mac
or a Java runtime. App Store Connect has taken builds through its public API since version 4.1, so
the command asks it directly and the upload needs no Mac: `connect.rs` announces the build and its
file, puts each part where App Store Connect says once the parts are seen to be the whole archive,
and asks for the verdict at widening intervals. The storage that takes the parts never sees the
account's token, and each request to the API carries one of its own that stands ten minutes
(`an_archive_reaches_the_build_app_store_connect_opened_for_it`). A part is sent again when it is
lost; an announcement is not, since App Store Connect may have carried it out
(`a_lost_part_is_sent_again_and_a_lost_announcement_is_not`). The network and the clock sit behind
the `Wire` trait, and both commands that reach the network share the client of `https.rs`.

A notarisation has a public API too, and it needs a second upload protocol with its own signature.
The bundle is staged and signed only on a Mac, where Xcode's `notarytool` and `stapler` are, so
`build/apple_signing/notary.rs` runs those in the bundle's publication: a bundle Apple refuses is
never published (`a_mac_bundle_is_published_only_once_notarised`). `notarytool` ends well for a
refused bundle, so the answer is read, not the exit code.

### One output policy, two audiences

Every command narrates through `src/ui.rs`, never by printing directly.
Human text goes to **stderr**; stdout is reserved for payloads a user would
pipe (completion scripts) and, under `--json`, for one NDJSON object per line
with an `event` discriminator (`doctor.check`, `device`, `run.app.log`, …).
`--quiet` drops narration but keeps warnings, errors and tool output. The policy
is a process-global `OnceLock` because a CLI has exactly one terminal.

Every listing and the dev loop emit JSON, not only a daemon, and JSON mode
never mixes human text into stdout.
The alternative — a `Context` parameter threaded through every helper — was
rejected as pure noise for commands that are free functions.

### `flui test` runs each test in a process of its own

A test that hangs is then stopped alone, with what it started, and one that aborts is named; in one
process for all, both end the report. It costs nothing that can be measured: the 513 tests of
`flui-widgets`' main program take 38.1 s in one process on four threads and 38.5 s in 513
processes, four at once (an empty test process starts and ends in 6 ms). The keeper that ends a test with a killed `flui`
(`flui_driver::process_tree`) came after these figures and adds some 0.3 ms a test. Workers that take a batch
of tests each were measured too: batches of 8 take 36.9 s, of 32 take 68.5 s and of 128 take
108.0 s, since the last batch runs on one core while the others wait.

Cargo alone knows what a test program is started with: its directory, the package's `CARGO_*`
variables, the path its dynamic libraries are found on. `commands/test/programs.rs` asks it. After
the build a second `cargo test` finds `flui` named the runner of this machine's programs, by
`CARGO_TARGET_<TRIPLE>_RUNNER`, which cargo reads before every file; `flui` started so writes down
what it was started with and runs nothing. The runner the project configures is read by cargo's
rules (`commands/test/host_runner.rs`), and each test starts through it. A program built for another
target runs whole in that second `cargo test`, through its own runner, and its report is read as
text.

`commands/test/harness_args.rs` divides what follows `--` by who answers it: the program's list, the
process of each test, or the run. `commands/test/run.rs` puts a run together: which tests, in what
order, and what comes of them.

`commands/test/pool.rs` starts each test through `src/process_tree.rs`: a kill-on-close job on
Windows, a process group on Unix. The group takes the test out of the terminal's foreground, so
Ctrl-C reaches it through `flui`, which stops what runs, says what ran and exits 130. The build
stays in the foreground, where a credential helper may ask for a password.

Libtest's own text is read (`commands/test/harness_report.rs`) where a program runs whole: the
documentation examples, a program with `harness = false`, one of another target. Libtest's JSON
output is unstable, and cargo names a target only in its text. The child's standard output and error
share one pipe (`CommandRunner::run_lines`), so a target's heading, which cargo prints to standard
error, comes before the cases it heads. A line the report does not recognise is shown under
`--verbose`. Cargo's own end decides whether such a run failed: where the failed tests of the
report do not account for it, the last 64 KiB of those lines are shown.

### `flui test --review` takes the bytes it showed

What differs from a reference waits in `<target>/flui-pending`, which a run names to its tests
(ADR-0610). `flui_driver::references` reads that store, compares, takes, refuses and drops, and draws the
page of `--page`; this crate has no reader of its own. `commands/test/review.rs` shows and asks, over any
reader and writer, so its tests need no terminal. `flui drive references` and the host of `flui mcp` hand the
rows of the protocol the store of the project in the working directory (`commands::test::pending_of`), and
neither connects to anything for them. That nothing is taken under `CI` is the driver's rule, whoever
asks. `commands/test/goldens.rs` counts what waits at the end of a run, whether a test of it held a
reference or not, and drops no change for that no test of it did (ADR-0610 §4).

### Interactivity is decided once, up front

`ui::is_interactive()` requires a terminal on stdin and stderr and none of
`CI`, `FLUI_NON_INTERACTIVE`, `--non-interactive`, `--json`. Anything that
would prompt (the `create` wizard) or read hot-keys (`run`) consults it and
fails with `CliError::NonInteractive` (exit 7) and a hint instead of blocking.
A CI job that forgot the project name gets a one-line fix, not a hung runner.
`flui test --review` lists what it would have asked of, says by `ui::no_prompt_reason()` why it did not ask, and
exits 1.

### Exit codes are a contract

`CliError::exit_code` maps every variant to a documented table (0 success,
1 any other failure, 2 usage or unsupported target, 3 environment, 4
build/test/lint/format failure, 5 device not found, 6 not a FLUI project, 7
needs a terminal, 130 interrupted). Scripts branch on the code; the text is for
people.

A context a command adds keeps the code of what it wraps. A `BuildError` is 3
when the machine lacks what the build needs, which
`BuildError::is_of_the_environment` alone lists, and 4 otherwise. A program the
host has not is told from one that failed where it is started
(`util::environment::not_started`; `a_build_exits_by_whose_fault_it_is`,
`a_build_without_a_toolchain_is_the_environments_failure`).

### External tools run with a deadline

`src/proc.rs` bounds every environment probe. `flui devices` once hung forever
on macOS because `Safari -v` launches Safari rather than printing a version;
browser versions are now read from `Info.plist` and every probe is killed at
its deadline and reported as a timeout. A `Problem` row, not an error, is the
result of a missing or hung tool: discovery never fails the command. The
builders' own probes run through the same deadline (`PROBE_TIMEOUT`):
`rustc --print target-libdir` and `rustc -vV` in `build/toolchain/environment.rs`,
`cargo ndk --version` in `build/android.rs`. The MSIX packager and `signtool` run through
`output_with_timeout` too, under ten and five minutes (`build/msix/tools.rs`).

### The dev loop multiplexes four sources

`flui run` drives one `dev_loop` over a `ReloadStrategy` (process restart, an
image session, a browser session or an Android session). The loop polls, in
priority order: the Ctrl-C flag (set by a
`tokio::signal` listener on its own thread), hot-keys from the `KeyReader`
thread, which reads raw bytes from a Unix terminal (`r`/`R`/`c`/`h`/`q`; there
are none elsewhere), the child's exit status, and the debounced source watcher.
The child never shares stdin (it is null, and the key reader owns the
terminal), and in `--json` mode its stdout and stderr are piped and forwarded as
`run.app.log` so the machine stream stays pure. A desktop `--agent` run that rebuilds on saves
pipes its stderr in human mode too, writing it on to the terminal and keeping the tail
`app.process` reads (`agent::app_process`). The child is
stopped on every exit path, including errors, so a failed `flui run` never
leaves an orphaned app; a real SIGINT with nobody at the keyboard exits 130, and so does a
`SIGTERM`, which reaches the CLI alone (`a_terminated_run_stops_its_app`).

## The build pipeline is a module, not a crate

`src/build/` has one consumer, this binary, and no framework dependency, so
it is a module rather than a crate: every builder, scaffold and cargo helper
in it exists because a command calls it. Its artifact-selection tests live
in `src/build/tests/` as unit modules; they build real Cargo fixtures and
re-execute the test binary as a worker.

### A web build writes its page; a project's own page is a named template

`flui build web` writes `index.html` on every build (`build::web_page`,
ADR-0255 decision 16). The page holds no inline script or style, so it runs
under `script-src 'self'; style-src 'self'`: it links `flui.css` and loads
`flui.js`, which imports and starts the module `wasm-bindgen` wrote. It names
`[web] base_href` as its `<base href>`, a checked `BaseHref` (absolute, plain
segments, no escape: it cannot name another site), states `[web] description`
and `[web] theme_color` escaped for their context, and asks for
`viewport-fit=cover`, which the host's safe area needs, and for
`<meta name="text-scale" content="scale">`, which gives the host the system's text
scale and turns off the page zoom Chromium on Windows applies in its place. The manifest is
written from `flui.toml` through `serde_json` (`web_page::manifest`) for a project that keeps none;
one it keeps is given the icons of `[app] icon` where it names no icons
(`a_kept_manifest_gets_only_the_icons_it_lacks`).

The page asks for the module and its code as it is read (`modulepreload`, `preload`) rather than one
after the other once each has arrived, which at a round trip of 150 ms starts the download of the
code 550 ms earlier. `flui.js` (`templates/web/flui.js`) shows the page loading until the event
`flui-first-frame` and says why it cannot start at `flui-start-failed`. It fetches the code itself, so
a file that did not arrive is told from code the browser cannot run, and raises the second event for
either and for a trap before the first frame; the runtime raises both for what only it
knows (`flui_native::page_start`). Events rather than calls, so a page of the application's own hears
them and may answer the second with `preventDefault()`
(`a_page_loads_until_its_first_frame_and_says_why_it_cannot_start`).

The page's code is one bundle, `pkg/<hash>/` (`build::web_bundle`):
`wasm-bindgen` writes `app.js`, `app_bg.wasm` and its snippets into
`pkg/.staging`, which starts empty, the build adds `flui.js` and `flui.css`,
and the directory is renamed to the first 16 hex digits of a SHA-256 over
every file's relative path and bytes, each prefixed by its length. A bundle
of that name already there is kept only when it hashes the same. The page is
written after the rename, and the earlier bundles and a leftover staging are
removed last, once every file of the build is written, so a build that fails
leaves the page it replaced and that page's bundle whole. Only entries whose
names the build makes are removed; other files in `pkg/` stay. The code a
page loads so has names its content decides and may be cached for good, and
`index.html` is the file to revalidate. The manifest, the icons and the
assets keep their own names (ADR-0384 §3: the runtime asks for an asset by
key). One hash names the directory rather than each file, so the files keep
the names `wasm-bindgen` gave them and reach each other by relative URL:
nothing generated is rewritten, unlike Flutter's per-file hashing, which
rewrites each script's `sourceMappingURL` and cannot rename a `.wasm`'s map.
Two builds into one output directory at once are not supported: each
removes the other's staging and bundles.

A project's page is never overridden in silence. An `index.html` in a
project's web platform directory that `[web] page` does not name stops the
build before anything compiles, with the two ways on: delete it, or name it
as the page template. `[web] page`, a kept page and the project's manifest
and icons are resolved against the directory of `flui.toml`, wherever the
build runs from. A template holds `{{flui_module}}`, which becomes the script
that starts the app (the build checks that it is there, not that it is
outside a comment), and may hold `{{flui_base}}`, `{{flui_manifest}}`,
`{{flui_stylesheet}}`, `{{flui_title}}`, `{{flui_description}}` and
`{{flui_theme_color}}`. Placeholders are replaced in one pass, left to right,
never inside a value the build put in, and values are escaped for HTML text
and quoted attribute values only (not for a script, a style or an unquoted
attribute), so a description that holds a placeholder's text stays
text (`a_value_holding_a_placeholder_stays_text`). `[web] theme_color` is a
`ThemeColor`, a hex colour or a CSS named colour from the list of CSS Color 4,
checked when `flui.toml` loads.

`flui run`'s server (`serve.rs`) serves the build under the same base path
and answers a navigation to a path whose last segment has no extension (a
trailing slash included) and that names no file with the page, which history
routing needs. A navigation is a request whose `Sec-Fetch-Mode` is
`navigate`, or, from a browser that sends none, whose `Accept` names HTML;
a `fetch()` (`Sec-Fetch-Mode: cors`) is none. It serves nothing outside the
build directory: the path is percent-decoded, a component that is not a plain
name or that holds a backslash, a colon or a NUL is refused, and a file is
opened only when its canonical path is still inside the directory and is
spelled as the request spells it (so no type is decided on another case of a
name). The `Host` check runs on a whole head with exactly one `Host`: a head
that reaches `MAX_HEAD` without its end is 431, none or two `Host`s 400, and
a `Host` other than the loopback (`localhost`, `127.0.0.1`, `[::1]`) 421,
against a page whose name is rebound to 127.0.0.1; with the method check, it
runs before any path's own answer, the reload poll's included. It serves at
most `MAX_CONNECTIONS` connections at once, of which at most `MAX_POLLS`
reload long polls; one poll past the second bound is answered at once with
the current generation (a short poll, which the page asks again a second
later). One connection past the first bound is answered 503 on a thread of
its own, counted until it closes, at most `MAX_REFUSALS` at once for at most
`REFUSAL` each, and past those closed unanswered, so the accepting thread
never waits on a refused client; a refused client has its request bytes read
before the close, so it reads the status. The page is served with the
generation it is (`reload.js?generation=N`), which its first poll waits past,
so a rebuild before that poll still reloads it. It cuts a request head off
at `REQUEST_HEAD` however slowly it arrives, and a response off at
`RESPONSE_WRITE` however slowly it is read (the socket's timeout is set again
only once the time left has shrunk by `WRITE_TIMEOUT_SLACK`), so a client that
stops reading gives its place back. Only a regular file is served: a FIFO, a
socket or a device is a 404 before it is opened, and on Unix the open is
non-blocking, since opening a FIFO for reading waits for a writer and would
hold the place for good. A file of the build is copied from disk as it is
written, so a large module is never held in memory once per connection; the
page, read whole to carry the reload script, is answered 500 past `MAX_PAGE`
before it is read. It sends `X-Content-Type-Options: nosniff`. A missing asset
and a request that is not a navigation get a 404 (`serve::tests`).

## The watcher is dev-machine code

`SourceWatcher` (`src/watch.rs`) watches files on the developer's machine;
nothing in a running app does. Keeping it here is what lets
`cargo install flui-cli` compile no framework code: the runtime half of hot
reload, `flui-hot-reload`, is linked by the app, and the two halves share
only a pair of environment-variable names.

A change is a write, a creation, a removal or a rename, never an open or a
close: a build reads every source and the manifest, and Linux reports each read
(`reading_the_sources_is_no_change`). A change is reported once no other has
come for the debounce window, at most two seconds after it began, and the
events that waited while the caller rebuilt join it, so one rebuild answers
them (`the_batches_waiting_for_a_busy_caller_are_one_change`). A file is
watched through its directory, filtered to its name, since an editor that
saves by rename replaces the inode a file watch sits on
(`a_watched_file_saved_by_rename_stays_watched`); a backend that lost events
reports every watched path.

### Finishing a probe transfers its captured output

The pipe reader owns a mutex-protected byte buffer shared with its drain thread,
retaining at most `MAX_CAPTURE_BYTES` (`8 MiB`) per stream and draining and
discarding any bytes past that bound so the child never blocks on a full pipe.
At the deadline (or when a timed-out probe drops the reader), the reader marks
capture closed and takes or frees the buffered bytes under the same lock, so a
detached grandchild holding the pipe open never accumulates further memory. The
existing `grandchild_holding_the_pipe_does_not_hang_the_probe` checks the
deadline and captured prefix on Unix, and
`pipe_reader_caps_captured_bytes_and_discards_late_writes_after_finish_or_drop`
holds the byte cap and post-finish/drop discard.

### Build selectors reach the selected platform unit

Web builds forward `--example` and `--package` through the existing Cargo target
resolver. Android APK builds compile the current package's library as its cdylib;
unsupported selectors are rejected before SDK probing rather than ignored.
`tests/cli_build.rs` drives the
public CLI. Its portable fixture delegates metadata and project discovery to
real Cargo, substitutes tool availability, and refuses compilation while
reporting the actual selected Cargo arguments. It verifies selection without
claiming a wasm compilation or Android delivery run.


### Generated crate names respect Rust's reserved edition keywords

Project names become bare crate identifiers in generated application source,
so validation refuses `gen` and `try` along with the other reserved keywords.
`tests/cli_errors.rs` includes public CLI rows for both names;
accepting either would create source that the selected Rust edition rejects.
