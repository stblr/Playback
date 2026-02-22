use std::collections::HashMap;

use anyhow::{Context, Result};
use bpaf::{OptionParser, Parser};
use chrono::{DateTime, SecondsFormat};
use regex_lite::{Captures, Regex};
use sqlite::{Connection, OpenFlags};
use tinyjson::JsonValue;
use ureq::unversioned::multipart::{Form, Part};

fn main() -> Result<()> {
    let options = options().run();

    let flags = OpenFlags::new().with_read_only();
    let main_db = Connection::open_with_flags(&options.main_db, flags)?;
    let downloads_db = options.downloads_db.unwrap_or(options.main_db);
    let downloads_db = Connection::open_with_flags(&downloads_db, flags)?;

    eprintln!("Guilds:");
    let guilds = main_db.prepare("SELECT id, name FROM servers")?;
    for guild in guilds {
        let guild = guild?;
        let id: i64 = guild.try_read("id")?;
        let name: &str = guild.try_read("name")?;
        eprintln!("    {id}: {name}");
    }

    let Some(guild) = options.guild else {
        eprintln!("No guild specified, stopping here");
        return Ok(());
    };

    eprintln!("Channels:");
    let mut channels = main_db.prepare(
        "
        SELECT id, name FROM channels
        WHERE server = :guild
        ",
    )?;
    channels.bind((":guild", guild))?;
    for channel in channels {
        let channel = channel?;
        let id: i64 = channel.try_read("id")?;
        let name: &str = channel.try_read("name")?;
        eprintln!("    {id}: #{name}");
    }

    let Some(channel) = options.channel else {
        eprintln!("No channel specified, stopping here");
        return Ok(());
    };

    let channel_mention = Regex::new(r"<#(\d+?)>")?;
    let user_mention = Regex::new(r"<@!?(\d+?)>")?;
    let role_mention = Regex::new(r"<@&(\d+?)>")?;
    let custom_emoji = Regex::new(r"<a?:([^:]+):(\d+?)>")?;
    let mut new_ids = HashMap::new();

    eprintln!("Messages:");
    let mut messages = main_db.prepare(
        "
        SELECT * FROM messages
        JOIN users ON users.id = messages.sender_id
        WHERE channel_id = :channel
        ",
    )?;
    messages.bind((":channel", channel))?;
    for message in messages.iter() {
        let read_blob = |url: &str| -> Result<Option<_>> {
            let mut blobs = downloads_db.prepare(
                "
                SELECT blob FROM download_blobs
                WHERE normalized_url = :url
                ",
            )?;
            blobs.bind((":url", url))?;
            let Some(blob) = blobs.iter().next() else {
                return Ok(None);
            };
            let blob = blob?;
            let blob: &[u8] = blob.try_read("blob")?;
            Ok(Some(blob.to_vec()))
        };

        let message = message?;
        let id: i64 = message.try_read("message_id")?;
        let user: i64 = message.try_read("sender_id")?;
        let text: &str = message.try_read("text")?;
        let timestamp: i64 = message.try_read("timestamp")?;
        let name: &str = message.try_read("name")?;
        let avatar_url: Option<&str> = message.try_read("avatar_url")?;

        let mut attachments = main_db.prepare(
            "
            SELECT normalized_url FROM attachments
            JOIN message_attachments
            WHERE message_id = :id
            AND attachments.attachment_id = message_attachments.attachment_id
            ",
        )?;
        attachments.bind((":id", id))?;
        let mut attachment_blobs = vec![];
        for attachment in attachments {
            let attachment = attachment?;
            let url: &str = attachment.try_read("normalized_url")?;
            let blob = read_blob(url)?;
            if let Some(blob) = blob {
                attachment_blobs.push(blob);
            }
        }

        let mut replied_to = main_db.prepare(
            "
            SELECT replied_to_id FROM message_replied_to
            WHERE message_id = :id
            ",
        )?;
        replied_to.bind((":id", id))?;
        let replied_to: Option<Result<_>> =
            replied_to.iter().next().transpose()?.map(|replied_to| {
                let replied_to: i64 = replied_to.try_read("replied_to_id")?;
                let replied_to = match (&options.base_url, new_ids.get(&replied_to)) {
                    (Some(base_url), Some(new_id)) => format!("{base_url}/{new_id}"),
                    _ => replied_to.to_string(),
                };
                Ok(format!("\u{21aa}\u{fe0f} {replied_to}"))
            });
        let replied_to = replied_to.transpose()?;

        let avatar_blob = avatar_url
            .map(|url| {
                let url = format!("https://cdn.discordapp.com/avatars/{user}/{url}.webp");
                read_blob(&url)
            })
            .transpose()?
            .flatten();
        let avatar_indicator = avatar_blob.as_ref().map_or_else(|| "", |_| "*");

        let text = replace_all(&channel_mention, text, |caps: &Captures| {
            let mut channels = main_db.prepare(
                "
                SELECT name FROM channels
                WHERE id = :id
                ",
            )?;
            let id = &caps[1];
            channels.bind((":id", id))?;
            let Some(channel) = channels.iter().next() else {
                return Ok(format!("#{id}"));
            };
            let channel = channel?;
            let name: &str = channel.try_read("name")?;
            Ok(format!("#{name}"))
        })?;
        let text = replace_all(&user_mention, &text, |caps: &Captures| {
            let mut users = main_db.prepare(
                "
                SELECT name FROM users
                WHERE id = :id
                ",
            )?;
            let id = &caps[1];
            users.bind((":id", id))?;
            let Some(user) = users.iter().next() else {
                return Ok(format!("@{id}"));
            };
            let user = user?;
            let name: &str = user.try_read("name")?;
            Ok(format!("@{name}"))
        })?;
        let text = role_mention.replace_all(&text, "@$1");
        let text = custom_emoji.replace_all(&text, ":$1:");

        let timestamp = DateTime::from_timestamp_millis(timestamp).context("Invalid timestamp")?;
        let timestamp = timestamp.to_rfc3339_opts(SecondsFormat::Millis, true);

        let mut edit_timestamps = main_db.prepare(
            "
            SELECT edit_timestamp FROM message_edit_timestamps
            WHERE message_id = :id
            ",
        )?;
        edit_timestamps.bind((":id", id))?;
        let edit_timestamp: Option<Result<_>> = edit_timestamps.iter().next().map(|timestamp| {
            let timestamp = timestamp?;
            let timestamp: i64 = timestamp.try_read("edit_timestamp")?;
            let timestamp = timestamp / 1000;
            Ok(format!("\u{270f}\u{fe0f} <t:{timestamp}>"))
        });
        let edit_timestamp = edit_timestamp.transpose()?;

        let mut reactions = main_db.prepare(
            "
            SELECT emoji_id, emoji_name, count FROM message_reactions
            WHERE message_id = :id
            ",
        )?;
        reactions.bind((":id", id))?;
        let reactions: Result<Vec<String>> = reactions
            .iter()
            .map(|reaction| {
                let reaction = reaction?;
                let id: Option<i64> = reaction.try_read("emoji_id")?;
                let name: &str = reaction.try_read("emoji_name")?;
                let count: i64 = reaction.try_read("count")?;
                let indicator = id.map_or_else(|| "", |_| ":");
                Ok(format!("{indicator}{name}{indicator} {count}"))
            })
            .collect();
        let reactions = reactions?;

        eprintln!(
            "    {id} {timestamp} {name}{avatar_indicator} T:{} A:{}{}{} R:{}",
            text.len(),
            attachment_blobs.len(),
            replied_to.as_ref().map_or_else(|| "", |_| " R"),
            edit_timestamp.as_ref().map_or_else(|| "", |_| " E"),
            reactions.len(),
        );

        let Some(webhook) = &options.webhook else {
            continue;
        };
        let webhook = format!("{webhook}?wait=true");

        let mut json = HashMap::new();
        json.insert("username".into(), "Playback".to_owned().into());
        let mut embeds = vec![];
        if let Some(replied_to) = replied_to {
            let mut embed = HashMap::new();
            embed.insert("description".into(), replied_to.into());
            embeds.push(embed.into());
        }
        let mut embed = HashMap::new();
        let mut author = HashMap::new();
        author.insert("name".into(), name.to_owned().into());
        if avatar_blob.is_some() {
            author.insert("icon_url".into(), "attachment://avatar.webp".to_owned().into());
        }
        embed.insert("author".into(), author.into());
        embed.insert("description".into(), text.into_owned().into());
        embed.insert("timestamp".into(), timestamp.into());
        embeds.push(embed.into());
        if let Some(edit_timestamp) = edit_timestamp {
            let mut embed = HashMap::new();
            embed.insert("description".into(), edit_timestamp.into());
            embeds.push(embed.into());
        }
        if !reactions.is_empty() {
            let mut embed = HashMap::new();
            embed.insert("description".into(), reactions.join(" · ").into());
            embeds.push(embed.into());
        }
        json.insert("embeds".into(), embeds.into());
        let json = JsonValue::from(json).stringify()?;

        let mut form = Form::new().text("payload_json", &json);
        if let Some(avatar_blob) = &avatar_blob {
            form = form.part(
                "avatar",
                Part::bytes(avatar_blob).file_name("avatar.webp").mime_str("image/webp")?,
            );
        }

        let mut response = ureq::post(webhook).send(form)?;
        let body = response.body_mut().read_to_string()?;
        let body: JsonValue = body.parse()?;
        let body: &HashMap<_, _> = body.get().context("Invalid JSON")?;
        let new_id = body.get("id").context("Invalid JSON")?;
        let new_id: &String = new_id.get().context("Invalid JSON")?;
        new_ids.insert(id, new_id.to_owned());
    }

    Ok(())
}

fn options() -> OptionParser<Options> {
    let main_db = bpaf::short('m').long("main-db").argument("MAIN_DB");
    let downloads_db = bpaf::short('d').long("downloads-db").argument("DOWNLOADS_DB").optional();
    let guild = bpaf::short('g').long("guild").argument("GUILD").optional();
    let channel = bpaf::short('c').long("channel").argument("CHANNEL").optional();
    let webhook = bpaf::short('w').long("webhook").argument("WEBHOOK").optional();
    let base_url = bpaf::short('b').long("base_url").argument("BASE_URL").optional();
    bpaf::construct!(Options { main_db, downloads_db, guild, channel, webhook, base_url })
        .to_options()
}

struct Options {
    main_db: String,
    downloads_db: Option<String>,
    guild: Option<i64>,
    channel: Option<i64>,
    webhook: Option<String>,
    base_url: Option<String>,
}

fn replace_all(
    re: &Regex,
    haystack: &str,
    replacement: impl Fn(&Captures) -> Result<String>,
) -> Result<String> {
    let mut new = String::with_capacity(haystack.len());
    let mut last_match = 0;
    for caps in re.captures_iter(haystack) {
        let m = caps.get(0).unwrap();
        new.push_str(&haystack[last_match..m.start()]);
        new.push_str(&replacement(&caps)?);
        last_match = m.end();
    }
    new.push_str(&haystack[last_match..]);
    Ok(new)
}
