# The lead form

Every seller has one public page with a short form. A lead opens its link on a phone, signed out, and leaves a name, a phone number, and a message. By the time the page thanks them, their card is in the seller's inbox, tagged "Web form".

## Find the link and share it

The form is made the first time its page is opened. The seller taps "Settings" at the top of any page of theirs, then "Lead form" on the settings page. An inbox with no lead has a shorter way: "Share your lead form" goes to the same page.

The page, titled "Lead form", shows the link under "Your link". It is the address the seller's browser has, then `/f/` and 16 characters picked at random from letters, digits, `-` and `_`: `/f/k3Jd8Qw2ZxP9mR4t`. The link is the seller's alone: no other form is at it, and nobody arrives at it without being told.

Tapping "Copy link" copies it and says "Copied". Share it wherever the seller's leads are: a status, a broadcast, a reply to an enquiry. Anyone who opens it sees the form, signed in or not.

Copying needs the browser's clipboard, which browsers lend on `https://`. Where they refuse, the page says "Could not copy the link. Press and hold the link to copy it.", and the link stays on the page to copy by hand.

## Switch the form off, and on again

Under "On or off", the page says whether the form is on, with one button, "Turn off" or "Turn on".

- "The form is on. Anyone with the link can fill it in."
- "The form is off. Its link shows a page that is not found."

An off form and a link that never existed are the same page to a lead: "Form not found". Turning the form on again brings back the same link, so a lead who kept it can use it again.

## What the lead sees

The seller's name is the page's title, with one line under it. Here the seller is named Ada Lovelace: "Leave a message with your name and number. It goes to Ada Lovelace." The lead never sees the seller's email address.

Then three fields and a button:

- "Name", 1 to 100 characters.
- "Phone number", starting with `+` and a country code.
- "Message (optional)", up to 2000 characters.
- "Send".

Whatever is wrong is said under its field before anything is sent:

- a name with nothing in it, or over 100 characters: "a name has 1 to 100 characters";
- a phone number with no country code: "Include the country code, for example +65 9123 4567";
- a message over 2000 characters: "a message has at most 2000 characters".

A send that goes through replaces the form with "Thank you." and "Ada Lovelace has your message." The lead is told nothing else: not whether their number is already in the inbox, since that is the seller's to know.

## Why the phone number needs a country code

On its own, `9123 4567` does not say which country it is in, and a number that cannot be placed in a country cannot be called from another one. The app writes every number the one way that is the same everywhere: `+`, the country code, then the number, as `+6591234567`. The card and the inbox's search read it that way (see [Leads](leads.md)).

The lead can write it with spaces, dashes, dots, or brackets, as the example does. The app takes those out.

## A person who sends again

- A double tap on "Send" is one submission, and makes one card.
- A person whose card is still open, and who sends again, gets no second card. Their card gains a note with what they wrote this time, marked "Sent again" (see [Leads](leads.md)).
- A person whose card was closed, and who sends again, gets a new card.

## The limit

One address can send 10 submissions a minute to one form. An eleventh is refused, and the page says "Too many submissions from this address. Try again in 37 seconds.", with the wait in it. Every attempt counts, the refused ones too. What was typed stays on the form for after the wait.

One field of the form is hidden, where only an automatic filler would write. A submission that filled it is dropped, and its filler sees "Thank you." all the same.

## Try it locally

With the setup in [Getting started](getting-started.md) done, run `just dev` and sign in as [Sign-in](sign-in.md) describes. Tap "Settings", then "Lead form", and copy the link.

Open the link in a private window, where nobody is signed in. Fill in the three fields and tap "Send", and the page says "Thank you."

Back in the first window, the card is in the inbox, tagged "Web form". The inbox does not change while it is in front of the seller: it reads its list again whenever its page comes back into view.

`just e2e` runs the whole way, from the sign-in to the card, and drops the database it ran on.
