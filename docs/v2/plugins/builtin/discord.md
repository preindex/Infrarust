# Discord whitelist plugin

`infrarust-plugin-discord` is an opt-in native plugin for linking Minecraft accounts to Discord and checking guild membership during backend admission. It requests only the Discord `GUILDS` gateway intent; membership is checked through the targeted guild-member HTTP endpoint.

Enable it with `--features plugin-discord` and grant the plugin `admission-guard` in the proxy plugin permissions. Configure the protected server with the `discord` admission namespace and its `communities` policy (Discord guild IDs). The legacy Docker labels `infrarust.whitelistThroughDiscord=true` and `infrarust.discordCommunity=<guild-id>` are translated by core into this policy. Use client-only routing for the protected route.

The plugin stores link records in its data directory (`links.json`) and reads optional `config.toml` settings for `[bot]`, `[links]`, `[gate]`, and `[membership]`. Set the bot token in `[bot].token`, or preferably provide `INFRARUST_BOT_TOKEN`; `INFRARUST_BOT_TOKEN_FILE` points to a secret file and takes precedence over the environment token. Tokens are redacted from `Debug` output. The bot needs to be invited to each configured Discord community and needs the `GUILDS` intent only.

Players without an existing link are held in limbo and shown a one-time code with instructions to run `/link code:<code>` in Discord. `/unlink` removes their link. Membership lookup failures and missing bot credentials fail closed; only confirmed membership allows a linked player. Confirmed member and non-member answers are cached for the configured positive and negative durations.
