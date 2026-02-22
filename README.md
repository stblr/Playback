# Playback

Very WIP and broken at the moment.

## How to use

Make a backup with [Discord History Tracker](https://github.com/chylex/Discord-History-Tracker).

Get the guild ID (the `-d` argument is optional if you have the downloads in the main archive):

```bash
playback \
    -m archive.dht \
    -d archive.dht_downloads
```

Get the channel ID:

```bash
playback \
    -m archive.dht \
    -d archive.dht_downloads \
    -g 836352113528537099
```

Create a webhook and get the channel URL.

Then run the whole thing:

```bash
playback \
    -m archive.dht \
    -d archive.dht_downloads \
    -g 836352113528537099 \
    -c 836352113528537102 \
    -w https://api.rory.server.spacebar.chat/api/webhooks/1475180648678292698/09LDBo6tWIl7d2RBg-bQUm7w2fjts__p \
    -b https://spacebar.chat/channels/1475180648678292698/1475180648711847133
```
