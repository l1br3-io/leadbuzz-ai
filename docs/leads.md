# Leads

Every lead is a card in one inbox, whatever brought it in. A card says who the person is, how to reach them, what they wrote, and where they came from. The seller finds it, opens it, moves its status, and keeps notes on it, all on a phone.

The home page, `/`, is the inbox. It needs a session: anyone not signed in is shown the way to [sign in](sign-in.md).

## The inbox

The inbox lists the seller's leads, newest first, 50 to a page, with "Load more" at the end of the list while another page follows. Each card says:

- the person's name, and how long ago the lead came, as "just now" or "5 min ago";
- the phone number;
- where the lead is, as a status tag, and where it came from: "Web form" or "Meta lead ad", with a campaign tag when the source gave one.

Tapping a card opens it. An inbox with no lead says "No leads yet", with "Share your lead form" as the way to the [lead form](lead-form.md)'s page.

The inbox does not change while it is in front of the seller. It reads its list again whenever its page comes back into view, so a card that came in while the seller was away is there.

## The chips and their counts

Above the list is one chip per status, and "All". Each chip says how many of the seller's leads are in it: "New 3", "Qualified 1".

One chip is pressed: the one the list is filtered by, or "All" when the list is not filtered. Tapping a chip leaves the leads in that status; tapping "All" brings back every lead. A filter that matches no lead says "No matching leads".

The counts are of the whole inbox and never change with the filter. With "New" pressed, "Qualified 1" still counts the qualified leads, which the list is not showing.

## Search

The search field, "Name or phone number", narrows the list once the typing pauses. What is typed matches any part of a name, whatever the case. Digits match the phone number, and whatever is not a digit can be left out on either side: `+65 9123` finds `+6591234567`. The search and the chip apply together, so with "New" pressed the search runs over the new leads only.

## The card

A card is a page of its own, at `/leads/<id>`, with the app's name at the top as the way back to the inbox. It shows the name, the phone number, the source and campaign tags, the status chips, the person's message, the timeline, and the way to add a note. When the person wrote nothing, it says "No message.".

Who a lead is stays as the source sent it: the name, the phone number, and the message cannot be changed in the app.

An address that is no lead of the seller's, whoever else's it is, opens on "Lead not found".

## The five statuses

A lead is in one of five statuses: New, Contacted, Qualified, Won, or Lost. Every lead arrives as New.

**Every change is the seller's.** The app does not learn what became of a conversation elsewhere, so nothing changes a status on the seller's behalf. On the card, the seller taps a status and the lead is in it at once; tapping the status the lead already has changes nothing. Any change is allowed, in any direction, and each one is written to the timeline. What separates Contacted from Qualified is for the seller to decide: the app records the change, and no more.

New, Contacted, and Qualified are open. Won and Lost are closed. A person has one open card at a time, which gives two rules:

- A person whose card is open and who sends again gets no second card. Their card gains a note that says what they sent this time, marked "Sent again".
- A person whose card is closed and who sends again gets a new card.

One change is refused: moving a closed card back to an open status while the person has another open card, which would give them two. The card says "this person already has an open card", and the status stays as it was.

## Notes

At the end of the card is a field, "Note", with "Add note" under it. A note has 1 to 2000 characters. It is on the timeline as soon as the server has it, and it is still there after a reload.

The seller's own notes have "Edit" and "Delete" under them. "Edit" opens the note in the field it was written in, with "Save" and "Cancel". "Delete" takes the note off the timeline at once: there is no step in between, and no way back.

A note the app wrote, the record of a person sending again, has neither. It is marked "Sent again", and stays as it was written.

## The timeline

Under the message is what has happened to the lead, oldest first. It opens with the arrival, "Arrived from Meta lead ad", with the campaign tag. Then come the status changes, "Moved from New to Contacted", and the notes, each in its place. Every entry says how long ago it was.

## Where a lead's fields come from

A lead is what a source submits, and the card holds it as sent.

| On the card | Where it comes from |
|---|---|
| Name, phone number, message | What the person wrote, on the source: a web form or a Meta lead ad. The phone number is always written the same way, `+` then the country code and the number, as `+6591234567` |
| Source tag | The way the lead came in: "Web form" or "Meta lead ad" |
| Campaign tag | A name the source gives the lead, such as the campaign of the ad. A lead can come without one, and then the card has no tag |
| Status | New on arrival; from then on, the seller's changes |
| Notes | The seller's own, and the app's record of a person sending again |

A source can deliver the same submission twice. That makes one lead, not two.

## Try it locally

With the setup in [Getting started](getting-started.md) done, run `just dev` and sign in as [Sign-in](sign-in.md) describes. The home page is then the inbox.

A fresh checkout has no lead, and its inbox says "No leads yet". The first lead comes in through the [lead form](lead-form.md). `just e2e` makes leads both ways, on the scratch database it runs on: seeded ones, to exercise the inbox and a card, and one sent through the lead form. It drops the database afterwards.
