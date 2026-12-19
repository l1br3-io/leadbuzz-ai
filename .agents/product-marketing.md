# Product Marketing Context

**Document version:** v1
**Last updated:** 2026-12-04

## Product Overview

**One-liner:** DropTerm is a drop-down terminal that appears on demand and keeps its shell session alive while hidden.
**What it does:** A shortcut summons a terminal surface and hides it again. Tabs, profiles, sessions, and Lua plugins let users keep their terminal setup close at hand.
**Product category:** Drop-down terminal emulator.
**Product type:** Open-source desktop application.
**Business model:** Free software under GPL-3.0-only; donations support expenses such as signing certificates and test hardware.

## Target Audience

**Target companies:** Not specified.
**Decision-makers:** Individual users; organizational buying roles are not established.
**Primary use case:** Quickly access a terminal without managing another window.
**Jobs to be done:**
- Summon a shell and return to the current work.
- Keep tabs, profiles, and sessions available across work.
- Automate or extend the terminal to fit a workflow.
**Use cases:** Local shell work, named profiles such as SSH sessions, and terminal automation.

The audience and jobs are inferred from product documentation, not customer interviews.

## Personas

No B2B buying personas have been established.

## Problems & Pain Points

**Core problem:** A conventional terminal window takes placement and switching to bring into view.
**Why alternatives fall short:** A window can interrupt the work surface; specific competitor shortcomings have not been independently verified.
**What it costs them:** Unknown.
**Emotional tension:** Unknown.

## Competitive Landscape

**Direct:** Yakuake and Guake are the documented drop-down-terminal reference points; comparative shortcomings are unverified.
**Secondary:** Conventional terminal emulators provide shell access through ordinary windows.
**Indirect:** Other ways of running commands; specific alternatives have not been researched.

## Differentiation

**Key differentiators:**
- Layer-shell overlay on supported Wayland desktops, with platform-specific alternatives and limitations.
- Persistent tabs and sessions, profiles, and a contextual chips band.
- Opt-in input suggestions, Lua plugins, and CLI/D-Bus control.
**How we do it differently:** A Rust and GPUI application integrates with desktop surfaces and keeps its shell session alive while hidden.
**Why that's better:** A user can bring up a terminal and return to work without managing its placement.
**Why customers choose us:** Not yet validated with customer research.

## Objections

These are inferred, not reported customer objections.

| Objection | Response |
|-----------|----------|
| Does it work on my desktop? | Describe the documented platform support tiers and limitations. |
| How do I set up the shortcut? | Point to the getting-started instructions for the user's desktop. |
| Can I trust plugins? | Explain that Lua plugins have full trust and link to the plugin trust model. |

**Anti-persona:** Not established.

## Switching Dynamics

Inferred, not validated through interviews.

**Push:** Managing and switching to a conventional terminal window.
**Pull:** Quick access to a persistent shell and a configurable setup.
**Habit:** Familiar terminal and existing configuration.
**Anxiety:** Platform maturity, setup effort, and plugin trust.

## Customer Language

**How they describe the problem:** No verified customer quotations.
**How they describe us:** No verified customer quotations.
**Words to use:** Drop-down terminal, summon, profiles, chips band, rich input.
**Words to avoid:** "Seamless" and claims of universal platform parity: documented limitations exist.
**Glossary:**

| Term | Meaning |
|------|---------|
| Summon | Show the terminal using its configured shortcut or control. |
| Profile | A named terminal preset including settings such as command and directory. |
| Chips band | The contextual strip showing items such as directory, process, and command information. |
| Rich input | Opt-in suggestions drawn from the tab's own history. |

## Brand Voice

Provisional, based on repository copy; performance data and founder writing were not available.

| Attribute | Means | Doesn't mean | Example line |
|-----------|-------|--------------|--------------|
| Direct | Lead with what the user can do. | Vague slogans. | "One keypress to your terminal." |
| Technically specific | Name relevant technologies and behavior. | Jargon without context. | "Written in Rust on GPUI." |
| Candid | State limitations and support levels. | Apologizing for every feature. | "Window mode (experimental)" |

**Tone by context:**
- Support: Clear and actionable.
- Launch: Energetic through specifics, not hype.
- Errors: State what happened and what to do.
- Sales: Not established.
- Social: More conversational while remaining precise.
**Terms we own:** Summon, chips band, profiles, rich input.
**Never use (and why):** "Seamless" or universal parity claims; desktop behavior and support vary.

## Proof Points

**Metrics:** None supplied.
**Customers:** None supplied.
**Testimonials:** None supplied.
**Value themes:**

| Theme | Proof |
|-------|-------|
| Local and open source | GPL-3.0-only application, with source and documentation in the repository. |
| Quick access | Documented summon and hide behavior, with the shell session retained while hidden. |
| Flexible setup | Documented tabs, profiles, sessions, Lua plugins, and CLI/D-Bus control. |

## Goals

**Business goal:** Unknown.
**Conversion action:** Install DropTerm, as reflected by the landing page's primary action.
**Current metrics:** Unknown.

## Learnings

*Decisions and tested lessons. Newest first.*

No tested learnings yet.

## Changelog

*Newest first. One line per revision: what changed and why.*

- v1 (2026-12-04) — Initial context.
