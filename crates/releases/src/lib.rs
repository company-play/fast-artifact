//! The stock releases fast-artifact behaves as, and where they differ.
//!
//! [`RELEASES`] lists the nine releases: the newest of each major of `actions/upload-artifact`
//! (v4 to v7) and `actions/download-artifact` (v4 to v8), each with its commit, the Node it runs
//! on, the `@actions/artifact` client it carries, and fast-artifact's own exact release of the
//! same major that behaves as it. [`Behaviour`] is the release one invocation
//! behaves as; every behaviour that differs between releases is one of its questions. A step
//! fast-artifact does not cover for a named release ends with [`UNCOVERED`] having done nothing
//! but write the one line [`Release::uncovered`] gives.

use std::fmt;

/// The exit status of a command that does not cover a step for the release it was named: it
/// would not give that release's result, so it wrote one error line and did nothing else. The
/// command otherwise exits 0, 1 or 2.
pub const UNCOVERED: u8 = 78;

/// A release number.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Version {
    /// The major number.
    pub major: u16,
    /// The minor number.
    pub minor: u16,
    /// The patch number.
    pub patch: u16,
}

impl Version {
    /// `major.minor.patch`.
    pub const fn new(major: u16, minor: u16, patch: u16) -> Self {
        Self { major, minor, patch }
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.patch)
    }
}

/// One of the two stock actions.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Action {
    /// `actions/upload-artifact`.
    Upload,
    /// `actions/download-artifact`.
    Download,
}

impl Action {
    /// Both actions, upload first.
    pub const ALL: [Self; 2] = [Self::Upload, Self::Download];

    /// The `fast-artifact` command that does what this action does: `upload` or `download`.
    pub fn command(self) -> &'static str {
        match self {
            Self::Upload => "upload",
            Self::Download => "download",
        }
    }

    /// The repository under `actions/`, and the name of fast-artifact's release repository.
    pub fn repo(self) -> &'static str {
        match self {
            Self::Upload => "upload-artifact",
            Self::Download => "download-artifact",
        }
    }
}

/// A stock release fast-artifact behaves as.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Release {
    /// Which action.
    pub action: Action,
    /// Its release number; the tag is `v` and this.
    pub version: Version,
    /// The commit the tag names.
    pub commit: &'static str,
    /// The Node its `action.yml` runs it on, as `runs.using` names it: `node20` or `node24`.
    pub node: &'static str,
    /// The `@actions/artifact` release its bundle carries.
    pub client: Version,
    /// fast-artifact's exact release that behaves as this stock release: of the same major,
    /// numbered on its own from `<major>.0.0`. Its tag never moves; the major's tag
    /// ([`Release::major_tag`]) names the newest exact release of the major.
    pub ours: Version,
}

impl Release {
    /// The stock release's tag: `v4.6.2`.
    pub fn tag(&self) -> String {
        format!("v{}", self.version)
    }

    /// The tag of fast-artifact's exact release that behaves as this one: `v4.0.0`.
    pub fn ours_tag(&self) -> String {
        format!("v{}", self.ours)
    }

    /// The major's tag, the same for the stock action and fast-artifact's: `v4`.
    pub fn major_tag(&self) -> String {
        format!("v{}", self.version.major)
    }

    /// The text of the one error line a command named this release writes for a step it does
    /// not cover, `what` saying what in the step it does not cover.
    pub fn uncovered(&self, what: &str) -> String {
        format!("fast-artifact does not cover this step as {self}: {what}. The stock {self} handles it.")
    }
}

impl fmt::Display for Release {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "actions/{}@v{}", self.action.repo(), self.version)
    }
}

/// The nine releases, uploads first, each action's oldest first.
pub static RELEASES: [Release; 9] = [
    Release {
        action: Action::Upload,
        version: Version::new(4, 6, 2),
        commit: "ea165f8d65b6e75b540449e92b4886f43607fa02",
        node: "node20",
        client: Version::new(2, 3, 2),
        ours: Version::new(4, 0, 0),
    },
    Release {
        action: Action::Upload,
        version: Version::new(5, 0, 0),
        commit: "330a01c490aca151604b8cf639adc76d48f6c5d4",
        node: "node20",
        client: Version::new(4, 0, 0),
        ours: Version::new(5, 0, 0),
    },
    Release {
        action: Action::Upload,
        version: Version::new(6, 0, 0),
        commit: "b7c566a772e6b6bfb58ed0dc250532a479d7789f",
        node: "node24",
        client: Version::new(5, 0, 1),
        ours: Version::new(6, 0, 0),
    },
    Release {
        action: Action::Upload,
        version: Version::new(7, 0, 2),
        commit: "cf430e030ddbb5b0abf93d22962f4752f3646cd9",
        node: "node24",
        client: Version::new(6, 3, 1),
        ours: Version::new(7, 0, 0),
    },
    Release {
        action: Action::Download,
        version: Version::new(4, 3, 0),
        commit: "d3f86a106a0bac45b974a628896c90dbdf5c8093",
        node: "node20",
        client: Version::new(2, 3, 2),
        ours: Version::new(4, 0, 0),
    },
    Release {
        action: Action::Download,
        version: Version::new(5, 0, 0),
        commit: "634f93cb2916e3fdff6788551b99b062d0335ce0",
        node: "node20",
        client: Version::new(2, 3, 2),
        ours: Version::new(5, 0, 0),
    },
    Release {
        action: Action::Download,
        version: Version::new(6, 0, 0),
        commit: "018cc2cf5baa6db3ef3c5f8a56943fffe632ef53",
        node: "node20",
        client: Version::new(4, 0, 0),
        ours: Version::new(6, 0, 0),
    },
    Release {
        action: Action::Download,
        version: Version::new(7, 0, 0),
        commit: "37930b1c2abaa49bbe596cd826c3c89aef350131",
        node: "node24",
        client: Version::new(5, 0, 1),
        ours: Version::new(7, 0, 0),
    },
    Release {
        action: Action::Download,
        version: Version::new(8, 0, 2),
        commit: "9000827ccba6bdab643e8b6fd33ac0654aef8333",
        node: "node24",
        client: Version::new(6, 3, 1),
        ours: Version::new(8, 0, 0),
    },
];

/// The `@actions/artifact` release the newest stock releases carry, which fast-artifact follows
/// when it is named no release.
const NEWEST_CLIENT: Version = Version::new(6, 3, 1);

/// The pinned release of `action` whose number is written `version` (`4.6.2`), if any.
pub fn release(action: Action, version: &str) -> Option<&'static Release> {
    RELEASES.iter().find(|release| release.action == action && release.version.to_string() == version)
}

/// The releases of `action`, oldest first.
pub fn releases(action: Action) -> impl Iterator<Item = &'static Release> {
    RELEASES.iter().filter(move |release| release.action == action)
}

/// The text of the one error line `fast-artifact <command> --as <version>` writes when `version`
/// is no pinned release of `action`.
pub fn unknown(action: Action, version: &str) -> String {
    let known: Vec<String> = releases(action).map(Release::tag).collect();
    format!(
        "fast-artifact covers no step as actions/{repo}@v{version}, only as {known}. The stock actions/{repo}@v{version} handles it.",
        repo = action.repo(),
        known = known.join(", ")
    )
}

/// The stock release one invocation behaves as: a pinned release (`--as`), or none, which
/// behaves as the newest releases.
///
/// Each method is one behaviour that differs between the releases; with no release each answers
/// as the newest release does.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Behaviour(Option<&'static Release>);

impl Behaviour {
    /// No release named: the newest behaviour, and every step run.
    pub const NEWEST: Self = Self(None);

    /// As `release`.
    pub const fn of(release: &'static Release) -> Self {
        Self(Some(release))
    }

    /// The release, when one is named.
    pub fn release(self) -> Option<&'static Release> {
        self.0
    }

    /// The `@actions/artifact` release followed, which the `User-Agent` names.
    pub fn client(self) -> Version {
        self.0.map_or(NEWEST_CLIENT, |release| release.client)
    }

    /// Whether the client is `at` or later.
    fn client_from(self, at: Version) -> bool {
        self.client() >= at
    }

    /// Whether the action's own major is `major` or later; true for no release.
    fn major_from(self, major: u16) -> bool {
        self.0.is_none_or(|release| release.version.major >= major)
    }

    /// Whether the action declares and reads the input `name`: `archive` from upload v7,
    /// `skip-decompress` and `digest-mismatch` from download v8, every other one of its
    /// action's inputs in every release.
    pub fn reads_input(self, name: &str) -> bool {
        match name {
            "archive" => self.reads_archive(),
            "skip-decompress" => self.reads_skip_decompress(),
            "digest-mismatch" => self.reads_digest_mismatch(),
            _ => true,
        }
    }

    /// Whether `ACTIONS_ARTIFACT_MAX_ARTIFACT_COUNT` is read (client 4.0.0 and later), which
    /// fails the step when it is not a number of at least 1. Before, a listing reads at most
    /// 1000 artifacts.
    pub fn reads_max_artifact_count(self) -> bool {
        self.client_from(Version::new(4, 0, 0))
    }

    /// Whether a REST listing reads every page up to its limit (client 4.0.0 and later). Before,
    /// it reads one page fewer than the artifacts fill, and past 1000 artifacts warns in other
    /// words.
    pub fn lists_every_page(self) -> bool {
        self.client_from(Version::new(4, 0, 0))
    }

    /// Whether a service call that fails waits 8 s first, takes a `429`'s `Retry-After`, and
    /// gives up when the waits would pass 120 s (client 6.3.0 and later). Before, the first wait
    /// is 3 s and nothing else bounds them.
    pub fn waits_by_retry_after(self) -> bool {
        self.client_from(Version::new(6, 3, 0))
    }

    /// Whether requests name the runner's `ACTIONS_ORCHESTRATION_ID` in their `User-Agent` as
    /// `actions_orchestration_id/<id>` (client 6; of the pinned clients, 6.3.1). Clients 5.0.1
    /// and earlier do not.
    pub fn sends_orchestration_id(self) -> bool {
        self.client_from(Version::new(6, 0, 0))
    }

    /// Whether the full-storage failure says usage is recalculated every 6 to 12 hours (clients
    /// before 6.0.0).
    pub fn quota_says_recalculated(self) -> bool {
        !self.client_from(Version::new(6, 0, 0))
    }

    /// Whether an upload is typed (client 6.2.0 and later): it creates a version 7 artifact
    /// naming its MIME type, gives the blob that type, and its lines name the uploaded file
    /// (`Uploading artifact: x.zip`, `SHA256 digest of uploaded artifact is`, `Artifact x
    /// successfully finalized`). Before, it creates a version 4 artifact with no MIME type, the
    /// blob's type is `zip`, and the lines say `SHA256 digest of uploaded artifact zip is` and
    /// `Artifact x.zip successfully finalized`, with no line naming the file.
    pub fn typed_upload(self) -> bool {
        self.client_from(Version::new(6, 2, 0))
    }

    /// Whether the upload reads its `archive` input (upload v7). Before, every upload is a zip
    /// and `archive` is not read.
    pub fn reads_archive(self) -> bool {
        self.major_from(7)
    }

    /// Whether a single artifact found by `pattern` or by listing the run lands in `path` itself
    /// (download v5 and later). Before, it lands in `path/<artifact name>` as several do.
    pub fn lone_artifact_into_path(self) -> bool {
        self.major_from(5)
    }

    /// Whether the download reads its `skip-decompress` input (download v8).
    pub fn reads_skip_decompress(self) -> bool {
        self.major_from(8)
    }

    /// Whether the download reads its `digest-mismatch` input (download v8), whose default
    /// `error` fails the step. Before, a mismatch only warns.
    pub fn reads_digest_mismatch(self) -> bool {
        self.major_from(8)
    }

    /// Whether an artifact that is not a zip is saved as a file (client 6.1.0 and later). Before,
    /// every artifact is unzipped, so one that is not a zip fails its download.
    pub fn saves_raw_payloads(self) -> bool {
        self.client_from(Version::new(6, 1, 0))
    }

    /// Whether a `\` before any character in a `pattern` with braces turns into a `.`, as the
    /// brace expansion of minimatch 10.1 does (download v8). Before (minimatch 9), only `\.`
    /// does.
    pub fn braces_escape_any_character(self) -> bool {
        self.major_from(8)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn releases_are_found_by_action_and_number() {
        assert_eq!(release(Action::Upload, "4.6.2").map(|release| release.commit), Some("ea165f8d65b6e75b540449e92b4886f43607fa02"));
        assert_eq!(release(Action::Download, "4.6.2"), None, "a number of the other action");
        assert_eq!(release(Action::Upload, "4.6"), None);
        assert_eq!(releases(Action::Upload).count(), 4);
        assert_eq!(releases(Action::Download).count(), 5);
        let newest = releases(Action::Download).last().unwrap();
        assert_eq!((newest.to_string(), newest.tag()), ("actions/download-artifact@v8.0.2".to_owned(), "v8.0.2".to_owned()));
    }

    #[test]
    fn our_exact_releases_are_of_the_stock_major_and_tagged_apart_from_it() {
        for release in &RELEASES {
            assert_eq!(release.ours.major, release.version.major, "{release}");
            assert_eq!(release.major_tag(), format!("v{}", release.version.major));
        }
        let upload = release(Action::Upload, "4.6.2").unwrap();
        assert_eq!((upload.tag(), upload.ours_tag(), upload.major_tag()), ("v4.6.2".to_owned(), "v4.0.0".to_owned(), "v4".to_owned()));
    }

    #[test]
    fn each_major_has_one_release_and_the_newest_carry_the_newest_client() {
        for action in Action::ALL {
            let majors: Vec<u16> = releases(action).map(|release| release.version.major).collect();
            let want: Vec<u16> = (4..=majors[majors.len() - 1]).collect();
            assert_eq!(majors, want, "{action:?}");
            assert_eq!(releases(action).last().unwrap().client, NEWEST_CLIENT);
        }
    }

    #[test]
    fn the_uncovered_and_unknown_lines_name_the_release_and_its_stock_action() {
        let release = release(Action::Upload, "4.6.2").unwrap();
        assert_eq!(
            release.uncovered("a compression-level of 12"),
            "fast-artifact does not cover this step as actions/upload-artifact@v4.6.2: a compression-level of 12. \
             The stock actions/upload-artifact@v4.6.2 handles it."
        );
        assert_eq!(
            unknown(Action::Download, "3.0.0"),
            "fast-artifact covers no step as actions/download-artifact@v3.0.0, only as v4.3.0, v5.0.0, v6.0.0, v7.0.0, v8.0.2. \
             The stock actions/download-artifact@v3.0.0 handles it."
        );
    }

    #[test]
    fn no_release_answers_as_the_newest() {
        let newest_upload = Behaviour::of(releases(Action::Upload).last().unwrap());
        let newest_download = Behaviour::of(releases(Action::Download).last().unwrap());
        let none = Behaviour::NEWEST;
        assert_eq!((none.release(), newest_upload.release().map(Release::tag)), (None, Some("v7.0.2".to_owned())));
        let upload_answers = |s: Behaviour| {
            [s.reads_max_artifact_count(), s.waits_by_retry_after(), s.quota_says_recalculated(), s.typed_upload(), s.reads_archive()]
        };
        assert_eq!(upload_answers(none), upload_answers(newest_upload));
        let download_answers = |s: Behaviour| {
            [
                s.reads_max_artifact_count(),
                s.lists_every_page(),
                s.lone_artifact_into_path(),
                s.reads_skip_decompress(),
                s.reads_digest_mismatch(),
                s.saves_raw_payloads(),
                s.braces_escape_any_character(),
            ]
        };
        assert_eq!(download_answers(none), download_answers(newest_download));
        assert_eq!(none.client(), newest_download.client());
    }

    #[test]
    fn only_the_6_clients_send_the_orchestration_id() {
        let sending: Vec<String> =
            RELEASES.iter().filter(|release| Behaviour::of(release).sends_orchestration_id()).map(ToString::to_string).collect();
        assert_eq!(sending, ["actions/upload-artifact@v7.0.2", "actions/download-artifact@v8.0.2"]);
        assert!(Behaviour::NEWEST.sends_orchestration_id());
    }

    #[test]
    fn the_inputs_each_release_reads() {
        let reading = |action, input: &str| -> Vec<String> {
            releases(action).filter(|release| Behaviour::of(release).reads_input(input)).map(Release::tag).collect()
        };
        assert_eq!(reading(Action::Upload, "archive"), ["v7.0.2"]);
        assert_eq!(reading(Action::Download, "skip-decompress"), ["v8.0.2"]);
        assert_eq!(reading(Action::Download, "digest-mismatch"), ["v8.0.2"]);
        assert_eq!(reading(Action::Download, "pattern").len(), 5);
    }

    #[test]
    fn the_answers_follow_each_release() {
        let at = |action, version| Behaviour::of(release(action, version).unwrap());
        let upload: Vec<[bool; 5]> = ["4.6.2", "5.0.0", "6.0.0", "7.0.2"]
            .map(|version| at(Action::Upload, version))
            .iter()
            .map(|s| {
                [s.reads_max_artifact_count(), s.typed_upload(), s.reads_archive(), s.waits_by_retry_after(), s.quota_says_recalculated()]
            })
            .collect();
        assert_eq!(
            upload,
            [
                [false, false, false, false, true],
                [true, false, false, false, true],
                [true, false, false, false, true],
                [true, true, true, true, false]
            ]
        );
        let download: Vec<[bool; 5]> = ["4.3.0", "5.0.0", "6.0.0", "7.0.0", "8.0.2"]
            .map(|version| at(Action::Download, version))
            .iter()
            .map(|s| {
                [
                    s.lists_every_page(),
                    s.lone_artifact_into_path(),
                    s.reads_digest_mismatch(),
                    s.saves_raw_payloads(),
                    s.braces_escape_any_character(),
                ]
            })
            .collect();
        assert_eq!(
            download,
            [
                [false, false, false, false, false],
                [false, true, false, false, false],
                [true, true, false, false, false],
                [true, true, false, false, false],
                [true, true, true, true, true]
            ]
        );
    }
}
