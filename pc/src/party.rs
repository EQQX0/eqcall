// SPDX-License-Identifier: GPL-3.0-or-later
//! The party's name and who is in it, read from PS App's party screen on the
//! phone. The names are other people's: shown, never saved or acted on.

use crate::adb;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Player {
    pub name: String,
    pub owner: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Party {
    pub name: String,
    /// Such as "2/16". The list holds only those on the phone's screen.
    pub count: String,
    pub players: Vec<Player>,
}

/// One attribute of a node in the screen dump.
fn attr(node: &str, key: &str) -> String {
    let start = format!(" {key}=\"");
    let value = node.split_once(&start).and_then(|(_, rest)| rest.split_once('"')).map_or("", |(value, _)| value);
    [("&apos;", "'"), ("&quot;", "\""), ("&lt;", "<"), ("&gt;", ">"), ("&amp;", "&")]
        .iter()
        .fold(value.to_owned(), |text, (from, to)| text.replace(from, to))
}

/// The party on PS App's party screen, if that's what `screen` is.
fn parse(screen: &str) -> Option<Party> {
    let (mut name, mut count, mut players) = (None, None, Vec::<Player>::new());
    for chunk in screen.split("<node ").skip(1) {
        let node = format!(" {chunk}");
        let (id, text) = (attr(&node, "resource-id"), attr(&node, "text"));
        if let Some(player) = id.strip_prefix("party-room-list-item-") {
            players.push(Player { name: player.to_owned(), owner: false });
        } else if id == "tag-label-text" && text == "Owner" {
            if let Some(player) = players.last_mut() {
                player.owner = true;
            }
        } else if id == "user-strand-description" {
            name.get_or_insert(text);
        } else if id == "section-header-title" {
            count = count.or_else(|| Some(text.strip_prefix("In party (")?.strip_suffix(')')?.to_owned()));
        }
    }
    Some(Party { name: name?, count: count?, players })
}

/// Brings PS App to the front, reads the screen, and goes home again if PS App
/// wasn't in front before. Nothing is written on the phone.
const LOOK: &str = "before=$(dumpsys window | grep mCurrentFocus); \
    monkey -p com.scee.psxandroid -c android.intent.category.LAUNCHER 1 >/dev/null 2>&1; sleep 2; \
    uiautomator dump /dev/tty; \
    case \"$before\" in *com.scee.psxandroid*) ;; *) input keyevent KEYCODE_HOME ;; esac";

/// Reads the party from the phone. Takes a few seconds.
pub fn read(serial: &str) -> Result<Party, String> {
    let screen = adb::run(Some(serial), &["exec-out", LOOK])?;
    parse(&screen).ok_or_else(|| "Unlock your phone and open the party in PS App, then press Refresh.".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCREEN: &str = r#"<?xml version='1.0'?><hierarchy>
<node text="Sam &amp; Co&apos;s Party" resource-id="user-strand-description" content-desc="" />
<node text="In party (2/16)" resource-id="section-header-title" content-desc="" />
<node text="" resource-id="party-room-list-item-Sam_01" content-desc="Sam_01, Online">
<node text="Sam_01" resource-id="title" content-desc="" />
<node text="Owner" resource-id="tag-label-text" content-desc="" /></node>
<node text="" resource-id="party-room-list-item-Kit K" content-desc="Kit K, Online">
<node text="Kit K" resource-id="title" content-desc="" /></node>
<node text="" resource-id="party-room-leave-button" content-desc="Leave Party" />
</hierarchy>"#;

    #[test]
    fn reads_the_name_the_count_and_the_players() {
        let player = |name: &str, owner| Player { name: name.to_owned(), owner };
        assert_eq!(
            parse(SCREEN),
            Some(Party {
                name: "Sam & Co's Party".to_owned(),
                count: "2/16".to_owned(),
                players: vec![player("Sam_01", true), player("Kit K", false)],
            })
        );
    }

    #[test]
    fn any_other_screen_is_not_a_party() {
        assert_eq!(parse(""), None);
        assert_eq!(parse(r#"<node text="Friends" resource-id="section-header-title" />"#), None);
    }
}
