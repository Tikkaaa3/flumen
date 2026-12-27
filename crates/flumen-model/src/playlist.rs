use crate::marks::WebUrl;

/// The playlist someone listens to while they focus: its web address, and
/// whether it opens as a session starts. One per database, off until it is
/// given an address and turned on.
#[derive(Clone, PartialEq, Eq, Default, Debug)]
pub struct Playlist {
    link: Option<WebUrl>,
    with_sessions: bool,
}

impl Playlist {
    /// `link`, when it is a page of the web. A playlist without one opens
    /// with nothing.
    pub fn new(link: Option<WebUrl>, with_sessions: bool) -> Playlist {
        let link = link.filter(|url| {
            let start = url.as_str().get(..4).unwrap_or_default();
            start.eq_ignore_ascii_case("http")
        });
        Playlist {
            with_sessions: with_sessions && link.is_some(),
            link,
        }
    }

    /// The address in `typed`, which may leave out its `https://`, or `None`
    /// when it isn't a page of the web.
    pub fn address(typed: &str) -> Option<WebUrl> {
        Playlist::new(WebUrl::from_typed(typed), false).link
    }

    pub fn link(&self) -> Option<&WebUrl> {
        self.link.as_ref()
    }

    /// Whether it opens as a session starts.
    pub fn with_sessions(&self) -> bool {
        self.with_sessions
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_playlist_is_a_page_of_the_web() {
        let kept = |typed| Playlist::address(typed).map(|url| url.as_str().to_owned());
        assert_eq!(
            kept(" https://open.spotify.com/playlist/37i9?si=a "),
            Some("https://open.spotify.com/playlist/37i9?si=a".into())
        );
        assert_eq!(
            kept("youtu.be/x?list=PL1"),
            Some("https://youtu.be/x?list=PL1".into())
        );
        assert!(kept("HTTP://example.com/a").is_some());
        for no in [
            "",
            "study music",
            "me@example.com",
            "mailto:me@example.com",
            "file:///C:/music.m3u",
            "javascript:alert(1)",
            "C:\\music\\list.m3u",
        ] {
            assert_eq!(kept(no), None, "{no:?}");
        }
    }

    #[test]
    fn it_opens_with_sessions_only_while_it_has_a_link() {
        let link = Playlist::address("example.com/list");
        assert!(Playlist::new(link.clone(), true).with_sessions());
        assert!(!Playlist::new(link, false).with_sessions());
        assert_eq!(Playlist::new(None, true), Playlist::default());
        let mail = WebUrl::parse("mailto:me@example.com");
        assert_eq!(Playlist::new(mail, true), Playlist::default());
    }
}
