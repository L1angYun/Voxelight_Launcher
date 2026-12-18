# Security

English | [简体中文](SECURITY.zh-CN.md)

## Reporting a vulnerability

Please do not open a public issue for a security problem. Report it privately on GitHub instead: [Report a vulnerability](https://github.com/L1angYun/Voxelight_Launcher/security/advisories/new) (you need a GitHub account). Only the maintainers can see the report.

Tell us:

- the launcher version (**Settings → About**) and your Windows version;
- what an attacker can do, and what they need first (a file you open, a server you join, a page on the network, access to your PC);
- the steps to reproduce it, with a proof of concept if you have one.

Chinese or English are both fine. We will reply in the report, keep you updated while we work on a fix, and publish an advisory when the fixed release is out. We credit you in the advisory and the changelog unless you would rather not be named. Please keep the details private until then.

## Supported versions

Fixes go into the next release: a stable release, and the Beta channel's next pre-release. Older versions are not patched separately; the launcher offers each update itself.

## Scope

In scope: Voxelight Launcher and Voxelight Setup as published in this repository's releases, including:

- Microsoft sign-in and the stored account tokens;
- the update check and the installer download;
- downloads of game files, mods, resource packs and modpacks, and the extraction of archives;
- starting Java and Minecraft, and the files the launcher writes;
- Lumen and the local MCP server the launcher runs for it.

Not vulnerabilities:

- **What Lumen's Full access allows.** In Full access, Lumen makes up to three changes per message without asking, and local MCP clients that have the session token can use all the launcher tools the server offers, without asking you. The launcher says so where you turn it on, and that is what the mode is for, so reports that it works this way are not vulnerabilities. Getting this while Full access is off, using the MCP server without the session token or from another computer, or skipping the questions Lumen always asks in its own chat (installing mods or packs, changing loaders, retrying failed downloads, starting, saving or joining servers) is one.
- Problems in Minecraft, Java, mods, or services the launcher uses (Microsoft, Mojang, Modrinth, CurseForge, download mirrors). Please report those to their owners.
- Attacks that need administrator rights, or control of your Windows account, before they start.
