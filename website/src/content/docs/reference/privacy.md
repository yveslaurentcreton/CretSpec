---
title: Privacy
description: CretSpec collects no personal data. What it connects to and what it stores on your computer.
---

CretSpec does not collect personal data. It has no telemetry, analytics, crash reports, accounts or update checks, and the maintainer receives nothing from your use of `cspec`.

## Network access

`cspec` runs on your computer and uses the network only through your own Git installation:

- It clones the repositories that your project refers to.
- It fetches guideline versions when you use `cspec guidelines update --fetch`.

Git connects to the hosts in your project's repository addresses, such as GitHub or your own server, with your own Git credentials. CretSpec does not store those credentials. The privacy policy of each host applies to these connections.

## Data on your computer

Your projects and the instructions generated for them stay in your workspace. Your default repository namespace is stored in `.cretspec/config.json` in your home directory, or in the directory set by `CRETSPEC_HOME`. You can delete this file at any time.

## Other services

- **Coding agents:** an agent you use in the workspace can read its files and may send them to its provider. That provider's privacy policy applies.
- **Downloads and this website:** GitHub hosts both, and the [GitHub Privacy Statement](https://docs.github.com/en/site-policy/privacy-policies/github-general-privacy-statement) applies. This website adds no analytics of its own.

## Questions

Open an issue in the [CretSpec repository](https://github.com/yveslaurentcreton/CretSpec/issues). Changes to this page are visible in its Git history.
