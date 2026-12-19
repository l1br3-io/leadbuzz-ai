# Project Brief: AI Lead CRM (Privyr-style, agent layer on top)

*Working name candidates at the bottom. Last consolidated: 2026-12-19.*

## 1. Product concept

A mobile-first CRM for solo sellers (insurance agents, property agents, tutors,
event organizers, freelancers) in SEA and Europe. It captures leads from ads,
web forms, and event registrations, buzzes the seller in seconds, and adds an
AI agent layer that drafts replies, scores leads, remembers conversations, and
writes follow-ups. The seller always taps send, from their personal WhatsApp.

One line: **Privyr's speed-to-lead loop, plus the conversation intelligence Privyr
deliberately doesn't have.**

## 2. How Privyr works (the model we're cloning)

Actors: Customer (lead) → Ad platform (Meta/Google/TikTok) → Privyr cloud
(webhook + storage) → Seller's phone (app) → WhatsApp (seller's own number).

The loop:
1. Customer fills an ad lead form (installs nothing, gives no permission).
2. Ad platform posts the lead to Privyr's webhook URL the moment it lands.
   One-time setup: the seller tapped "Allow" to connect their ad account
   (OAuth; Meta streams only that seller's leadgen events).
3. Privyr saves the lead as a card tagged with source and campaign.
4. Push notification buzzes the seller within seconds (FCM/APNs, free).
5. Seller opens the lead card: source, contact, notes, reminders.
6. Tap "WhatsApp": a deep link (wa.me/number?text=...) opens the chat with a
   pre-typed greeting. Privyr never touches WhatsApp itself.
7. Seller checks and hits send from their personal number.
8. The conversation stays inside WhatsApp. Privyr sees none of it (blind spot).
9. Seller tracks status, reminders, and content-link opens back in the app.

Multiple sources all dump into one inbox, each card labeled with its origin.

## 3. Why the deep-link model is the key decision

- Webhooks, push, deep links cost nothing per message. No WhatsApp Business
  API fees, no template approvals, no ban risk, no number migration.
- Privyr's freemium margins exist because of this. We keep it.
- Trade-off: we cannot fully automate sending. AI writes, human taps send.
  That constraint is a feature (compliance), not a bug.

## 4. The opportunity over Privyr

Privyr is blind to conversations. Everything valuable sits behind that wall:

- Voice notes: SEA sellers run on them; Privyr ignores them.
- Follow-ups: Privyr does dumb timers; an agent writes the actual message.
- Qualification: no reading of what the lead actually said.
- Daily briefing: who to chase today, in what order, replies ready.

## 5. AI architecture decision

**Use the OpenClaw pattern, not OpenClaw the software.** OpenClaw (ex
Clawdbot/Moltbot) proves the model: an always-on agent with skills, plugins,
persistent memory, and messaging channels. But it is a self-hosted daemon with
unofficial WhatsApp access and documented security issues. Not shippable to
consumers.

Our version: a normal mobile app whose backend runs an agent loop with tools:
- Tools: webhook intake, lead DB, deep-link builder, transcriber,
  template library, scheduler.
- Memory: per-lead (messages, objections, content opens).
- Channels: WhatsApp today; Instagram DMs, Telegram later.

**Engineering rule: deterministic backbone, agent on top.** Webhooks, storage,
push, deep links must work with the LLM off. Running out of AI credits makes
the app less smart, never less functional.

## 6. AI feature catalog (build order)

1. Lead scoring, dedupe, routing on webhook arrival
2. Reply drafting in seller's tone (approve-and-send via deep link)
3. Follow-up generation with timing
4. Morning briefing ("these 5, in this order")
5. Voice note transcription and summary (differentiator)
6. Conversation summarization from exports/screenshots, with consent
7. Personalized quotes/catalogs per lead; open-tracking feeds scoring
8. Objection and buying-signal detection
9. Translation (multilingual SEA + EU)

Fastest payoff: 1, 2, 3. Biggest differentiator: 5 and 6.

## 7. Events work the same way

Any "someone raised their hand" moment that can ring a webhook fits:
- Registration platforms (Eventbrite, Luma, Google Forms, own site) push
  instant webhooks: confirm → remind → follow up, all agent-drafted.
- Facebook Events RSVPs are the weak source (no instant webhook, restricted
  attendee API). Workaround: run registration as a Facebook Lead Ad. Instant
  webhook again.
- GDPR: attendee data needs consent checkbox, privacy notice, retention rule
  (e.g. delete 12 months after event), and deletion on request.

## 8. Cost model

Free to operate: webhooks, deep links, FCM push, free-tier DB/hosting,
free-tier LLMs for development.

Not free:
- Apple Developer $99/yr, Google Play $25 once (~$124 to ship in stores).
- LLM tokens in production (small with model routing; scale with usage).
- Time: weeks to months of build, edge cases, GDPR, app review.
- Distribution: building is free, users are not.

## 9. AI access strategy (three lanes, BYOK first)

Order below is build priority, not signup order. The platform lane is least
prio (owner, 2026-12-19): it costs us money per user, so it ships only after
the BYOK lanes work and there are users worth subsidizing.

1. **Connect OpenRouter (free)**: one key, many free models. Limits:
   50 requests/day free, 1000/day after one-time $10 top-up (per model
   variant). Best for early adopters. Caveats: free models are weaker, so
   use them for invisible work (scoring, summaries); customer-facing drafts
   deserve the best lane the user has. Prompts pass through OpenRouter:
   list it in the privacy policy (GDPR).
2. **Bring any provider key** (OpenAI, Anthropic, local via their own setup).
3. **leadbuzz AI (platform key)**, least prio, added later: ~20 free AI
   drafts/month, zero setup. Key lives server-side only (never in the app
   bundle). Model routing: cheap small model for scoring/tagging, good model
   only for drafting. Hard per-user rate limits on our key.

Never embed any key in the mobile app. Running out of credits pauses AI
features only.

## 10. Naming (shortlist)

1. **Backstory** (recommended) - the agent knows every lead's backstory;
   tagline: "Know every lead like a regular."
2. **Turnout** - events attendance + pipeline yield, if events are the wedge.
3. **Tapclose** - the approve-and-send mechanic, most literal.

Checked before committing: domain (.com/.app), trademark in SG + EU,
social handles, spell-after-hearing test, meaning check in Bahasa, Tagalog,
Thai, Spanish, German.

## 11. Suggested build order

1. Lead intake: Meta Lead Ads webhook + web form, push notification, lead cards.
2. Deep-link replies with editable templates (no AI yet, ship fast).
3. AI features (scoring + drafted replies) on BYOK lanes only.
4. Voice note transcription.
5. Follow-up engine + daily briefing.
6. leadbuzz platform AI (free drafts + credits + model routing) + events sources.
7. GDPR hardening before any EU marketing.

## 12. Decisions log

Working decisions, newest last. The live module index is `SPEC.md` (local).

- **Core API is all Rust** (2026-12-19). axum + tokio + sqlx, one binary on one
  small node. No library this product needs is missing from Rust.
- **The database is Postgres from day one** (2026-12-19, owner decision). It
  replaces a SQLite-first draft made the same day, before any code existed.
  Tests and compile-time checked queries run against a real Postgres, so every
  dev machine and CI needs one. Where it is hosted (same server or a managed
  service) is decided in the deploy spec.
- **The AI module stays thin** (2026-12-19). Prompt work is trial and error,
  which Rust does not speed up, so all AI code sits behind one interface
  (draft a reply for this lead). The backbone never imports it.
- **MVP client is a mobile-first PWA** (2026-12-19). Standard Web Push: Android
  now, iOS 16.4+ once installed to the home screen. The API is client-agnostic,
  so the client stack (stay PWA, React Native, native) is re-decided before
  any store release. The ~$124 store cost waits until the loop is validated.
- **MVP scope is the Privyr loop with zero AI** (2026-12-19). Accounts, web-form
  lead capture, lead inbox with status and notes, push, WhatsApp deep-link
  reply, Meta Lead Ads intake, account deletion, deployment. Every §6 feature
  ships after.
- **The web form ships before Meta** (2026-12-19). The loop becomes demoable
  without Meta App Review, which is the long pole; that review track starts in
  parallel, not in the build order.
- **Workflow** (2026-12-19). Modules are specced one at a time in build order
  (`SPEC.md` index, `SPEC-<id>.md` each). After each module's spec is approved,
  `/planning` writes its task chunk before the next module is specced.
