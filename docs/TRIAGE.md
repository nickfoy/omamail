# Triage — design draft

Status: draft for review (2026-12-05). Branch `agent-triage` of the nickfoy/omamail fork.

Triage is how mail gets decided. Most of it is decided before you arrive: a
background runner pre-triages every mailbox, so a session opens with piles to
confirm in one click, then only the conversations that need you, each led by a
one-line TLDR. Every message you send gets a follow-up, and a commitment ledger
tracks what you owe and what you are owed. Conversations that need work can be
delegated to Hermes, which comes back with a reply for you to send. Every
decision trains the model, which starts from your mail history on day one.

**One rule above all: only a human presses Send.** Agents and automation
choose, write and prepare; they never send.

## Requirements

| ID | Requirement | Section |
|---|---|---|
| R01 | Quick: no unnecessary clicks, OKs or confirmations; the next item opens by itself until you leave Triage | [Triage screen](#the-triage-screen) |
| R02 | Learns from decisions and suggests with a confidence | [Learning](#learning-and-confidence) |
| R03 | Per-decision automation above a confidence | [Automation](#automation-and-pre-triage) |
| R04 | One decision per conversation, from the most recent message | [Conversations](#conversations) |
| R05 | Decisions: Noise, Reply, Act, Watch, Skip | [Inbox decisions](#inbox-decisions) |
| R06 | Every sent message gets a follow-up; Outbox management matters as much as Inbox | [Sent follow-ups](#sent-follow-ups) |
| R07 | Archived mail is naked: no flags and no state categories; at most one kind category | [Naked archive](#archiving-is-naked) |
| R08 | Pre-triage, then confirm in batches | [Automation and pre-triage](#automation-and-pre-triage) |
| R09 | Learn from mail history on day one; explicit sender rules | [Learning](#learning-and-confidence) |
| R10 | Delegate a conversation to a teammate (loop in or forward) or to Hermes (Dale), without losing sight of the ask | [Delegate](#delegate) |
| R11 | Commitment ledger: promises in both directions, extracted automatically | [Commitments](#commitment-ledger) |
| R12 | Replies grounded in calendar, Odoo, past threads, Hermes memory and your writing style | [Grounded replies](#grounded-replies) |
| R13 | Screener for first-time senders | [Screener](#screener) |
| R14 | Client response clocks | [Client clocks](#client-response-clocks) |
| R15 | TLDR: lead with the ask, and what changed | [TLDR](#tldr) |
| R16 | Voice: dictate and revise replies | [Voice](#voice) |
| R17 | Unsubscribe + Noise forever; Accept/Decline invites; Teams messages | [More decisions](#more-one-click-decisions) |
| R18 | Daily Digest: newsletters and AI news summarized for the end of the day | [Digest](#daily-digest) |
| R19 | Travel: travel mail reaches TripIt and stays in the Inbox until its trip is completed, then is archived | [Travel](#travel) |
| R20 | Orders & Receipts: receipts, order confirmations, order status, delivery notifications | [Orders & Receipts](#orders--receipts) |

## Mailbox state model

Triage state lives in Outlook, as categories and follow-up flags, so it is
visible on every device and survives this app. Omamail's views are built from
it.

| State | Folder | Category | Follow-up flag |
|---|---|---|---|
| Untriaged | Inbox | none | none |
| Act | Inbox | `Act` | flagged, due = deadline |
| Watch | Inbox | `Watch` | none |
| Delegated | Inbox | `Delegated` | flagged, due = when to check back |
| Travel, trip not over | Inbox | `Travel` | none |
| Done (Noise, replied, captured for Digest) | Archive | **none** | **none** |
| Filed (Finance, Orders, Know, trip over) | Archive | its kind: `Finance`, `Orders`, `Know` or `Travel` | **none** |
| Bill to pay | Inbox | `Act` and `Finance` | flagged, due = pay by |
| Waiting on them | Sent Items | `Waiting` | flagged, due = when to chase |
| I owe them | Sent Items | `Owe` | flagged, due = when I must deliver |

A conversation is in the Inbox queue when it is in the Inbox with no `Act`,
`Watch`, `Delegated` or `Travel` category. Removing a category in Outlook puts it back.
New mail on an Act conversation puts it back in the queue with its category
kept; new mail on a Watch conversation produces a Watch update instead.

Omamail views built from this state: **Act** (by due date), **Watch**,
**Follow-ups** (Waiting and Owe, by due date) and **Commitments**.

## Inbox decisions

A decision applies to **every queued message of the conversation** (R04).

| Decision | What happens |
|---|---|
| **Noise** | Archive, naked. Mark read. |
| **Digest** | Captured for today's [Digest](#daily-digest), then archived naked. One click on *Always* makes it a sender rule. |
| **Know** | Information worth keeping: archived with the `Know` category and marked read, and saved to Hermes's memory (the Obsidian vault) with a short summary, for you and Dale to find later. Until the Hermes link exists (phase 7) the decision is kept and the save waits. |
| **Travel** | Category `Travel` (TripIt picks the mail up by Inbox Sync); stays in the Inbox until the trip is over, then archived naked. |
| **Orders** | Receipts, order confirmations, shipping and delivery notices: added to its order in [Orders & Receipts](#orders--receipts); archived with the `Orders` category. |
| **Finance** | Statements and other money mail with nothing to do: archived with the `Finance` category, so you know you have it and can find it. |
| **Bill** | A bill to pay: Pay-by row (the deadlines); categories `Act` and `Finance` and a follow-up flag due on that day. Stays in the Inbox until paid, then filed as Finance. |
| **Reply** | Reply row: suggestions, already written. Choose one, edit inline (typing or voice), press a split **Send** that also sets the follow-up. Then archive, naked. Nothing goes to Drafts. |
| **Act** | Deadline row. Category `Act` + follow-up flag due on the deadline. Stays in the Inbox. |
| **Watch** | Category `Watch`; stays in the Inbox; on the watch list. |
| **Delegate** | Delegate row: hand the conversation to a teammate (loop them in, or forward with a note) or to Dale. The ask stays tracked until it is handled. See [Delegate](#delegate). |
| **Skip** | Nothing; comes back first next run; never training data. |

**Deadlines** (local time; settings): Today = today 17:00; Tomorrow = next
working day 17:00; +2 = two working days ahead 17:00; This Week = Friday this
week 17:00; Next Week = Friday next week 17:00. Working days skip weekends; on a
Friday, This Week means today. Where the email states a date ("by the 14th"),
the suggestion uses it.

Sends go through Omamail's normal outbox with its short undo window.

**Already answered.** A conversation you replied to after its newest waiting
message (a message in Sent, later, addressed to that sender) is not shown: you
answered it in Outlook, on a phone, or from Triage while its filing did not
finish. Triage files it as Reply for you (`source: implicit`: archived naked,
marked read), and it is listed in Auto-triaged as "you had replied", with Undo.
Once undone, it stays in the queue for you to decide. A forward to someone else
is not an answer. The queue reads the newest page of Sent before it is built.

## More one-click decisions

Shown when they apply, beside the main buttons (R17):

- **Unsubscribe + Noise forever** on mail with a `List-Unsubscribe` header: uses
  Omamail's existing one-click unsubscribe, archives naked, and adds a sender
  rule so anything else from the sender is Noise.
- **Accept / Maybe / Decline** on meeting invitations: answered from Triage
  through Omamail's existing invitation support, with the conflict shown
  ("clashes with Pinanga standup"). Then archive, naked.
- **Teams messages** (later phase): chats and channel mentions in the same
  queues, with Reply, Act, Watch, Delegate and Noise (mark read). Needs the
  `Chat.Read` / `ChatMessage.Send` permissions added to the two Omamail apps.

## Sent follow-ups

Every message you send, in Triage or anywhere else, gets a follow-up (R06).

| Follow-up | Mailbox | Clears when |
|---|---|---|
| **Waiting on them** + date | Sent message: `Waiting` + flag | They reply (automatically), or you mark Done |
| **I owe them** + date | Sent message: `Owe` + flag | You send on the conversation again, or mark Done |
| **None** | — | — |

In Triage the follow-up is chosen with the send:

```
[ Send · Waiting until Fri ★ ]  [ Send · no follow-up ]  [ Send · other… ]
```

The ★ choice comes from the [commitment ledger](#commitment-ledger): a question
you asked suggests *Waiting*; a promise you made suggests *Owe* with the date you
promised. Sends made outside Triage (the composer, Outlook on the phone) get
their follow-up from the ledger automatically when it is confident, and
otherwise appear in the **Sent** queue.

Due follow-ups appear in the **Follow-ups** queue:

| Decision | What happens |
|---|---|
| **Nudge** | Chaser suggestions, already written; you send; follow-up moves to a new date |
| **Extend** | Deadline row; flag moves |
| **Delegate** | Hand the chase or the deliverable to a teammate or to Dale |
| **Done** | Category and flag removed |

### Follow-ups (built, phase 5 slice 1)

- **Follow-ups** is a tab of the Triage page, per mailbox: open follow-ups by
  Overdue / Due today / Later, then **Sent without a follow-up** (the newest
  send of each conversation in the last 7 days, to someone other than you, that
  has none, was not sent from Triage and was not marked *No follow-up*).
- An open follow-up offers **Nudge…** (Waiting) or **Reply…** (Owe), which open
  a reply to everyone in the composer (you write it and press Send),
  **Extend…** (the deadline chips) and **Done**. A send offers **Waiting on
  them…**, **I owe them…** (with a date) and **No follow-up**. Each change has
  Undo in its toast.
- Clearing is automatic, on opening Follow-ups and on every runner pass:
  *Waiting* clears when anyone writes on the conversation after it (they
  replied; or you wrote again, a nudge, and the newer send takes over in
  *Sent without a follow-up*); *Owe* clears when you write on it again. A
  cleared one is recorded `followup-cleared` (`source: auto`) and shows in
  Auto-triaged with Undo.
- Decisions are `followup-waiting|owe|done|none|cleared` in the decisions
  table, with the message's prior categories and flag for Undo. No schema
  change.
- Not yet: chaser texts written for you (with the commitment ledger, slice 3),
  Delegate on a follow-up (phase 7, Dale).

## Commitment ledger

R11. The AI reads every message you receive and send and extracts commitments in
both directions:

- **You owe**: "I'll send the revised quote Thursday."
- **They owe**: "We'll confirm the venue by Friday."

Each commitment has who, what, due date, the source message and a status.
They feed:

- the follow-up suggestion on every send (Owe / Waiting and the date);
- the **Commitments** view: what you owe today, this week, overdue; who is
  late with what;
- the **morning brief** (desktop and Hermes Dale): due today, overdue, Watch
  updates, clients waiting;
- automatic clearing: when a later message fulfils a commitment ("attached is
  the quote"), it is proposed as done.

The ledger lives in the local store; the Outlook flags on Sent Items mirror its
open items so they show on the phone.

### Commitment ledger (built, phase 5 slice 3)

- **What is read:** every send to someone else, and Inbox mail OpenAI read as
  Reply, Act or Watch or that comes from a client, from the last 14 days. Each
  message is read once (store schema v5, `commitment_reads`), up to 30 per
  runner pass. Reading uses OpenAI's Responses API (`gpt-6-luna`, structured
  output), because the Decisions API can only pick one answer from a list.
- **Each promise:** who, what (under 12 words), when it is due (the end of
  that working day, 17:00) and the message it came from, in the existing
  `commitments` table. Promises are either *owe* (you promised it, or were
  asked for it with a date) or *waiting* (they promised you, or you asked).
- **Commitments tab:** per mailbox, *I owe*, then *Waiting on them*, each
  grouped Overdue / Due today / Later / No date. Each row has **Reply…** (owe)
  or **Nudge…** (waiting), which open a reply to everyone in the composer,
  plus **Extend…**, **Done** and **Not a promise**, each with Undo. Done
  promises stay listed for a week with **Reopen**.
- **Nothing closes on its own:** when the conversation moved on since (you
  wrote again on one you owe; they wrote back on one you wait on), the row asks
  "Done?" and Done becomes the main button.
- **Suggestions:**
  - on *Sent without a follow-up*, a send with a promise gets a one-press
    button ("You owe them · Thu 10"); an undated one defaults to Friday;
  - in Triage, a pause in typing a reply reads the draft, and the Send button
    takes the follow-up it implies (what you promise, else what you ask),
    until you choose one yourself.
- **Nothing is set in Outlook without you:** sends made outside Triage get a
  suggestion, never a flag.
- **Not yet:** the morning brief, fulfilment detection ("attached is the
  quote"), chaser texts, Delegate.

## Archiving is naked

R07. Whenever Omamail archives a conversation, for any reason, its follow-up
flags and every category that says something is still open are removed first,
so finished mail never looks unfinished anywhere.

| Categories | Meaning | On archived mail |
|---|---|---|
| **State**: `Act`, `Watch`, `Delegated`, `Waiting`, `Owe` | something is open | always removed, with the flag |
| **Kind**: `Finance`, `Orders`, `Know`, `Travel` | what the mail is | kept: one per message |

Outlook's own colour categories are removed too. A kind lets filed mail be found
in Outlook on any device (the M365 provider has no folders of its own), and it is
what the Finance, Orders & Receipts and Know views read. Mail archived from
Outlook or the phone is swept by the background runner, which clears leftover
state categories and flags in the Archive folder.

In the M365 provider, archiving clears categories unless the request names the
ones to keep (`m365.modify` with `removeLabelIds: ["INBOX"]` and `categories`);
a flag is never kept.

## Screener

R13, after HEY. The first message from a sender you have never received mail
from or written to goes to the **Screener** pile at the top of the session:

```
New senders (5)
 Acme Corp <bob@acme.com>   "Intro: logistics partnership"   [Yes] [Client] [Digest] [No]
```

- **Yes**: the sender is let in; the conversation joins the normal queue.
- **Digest**: everything from this sender goes to the Digest.
- **Client**: Yes, and the domain (or the address, for public mail domains) is
  added to the client list.
- **No**: Noise forever for that sender (a sender rule), archived naked;
  unsubscribed where the mail supports it.

History bootstrap marks everyone you have corresponded with as already screened,
so the Screener only shows genuinely new senders.

## TLDR

R15. Every conversation opens with a TLDR above the message:

```
TLDR  Jane asks: revised quote by Friday?        Changed: she accepted the 3-year term
```

- **The ask**: one line saying what the sender wants from you, or "FYI" when
  nothing.
- **Changed**: for conversations with earlier messages, what is new since the
  last message you saw or sent.

TLDRs are prepared in advance with the suggestions, so they are there when the
conversation opens. Most decisions can be made from the TLDR; the full message
is below it, and the ask is set at title size, second only to the subject.

**Built (2026-12-11).** OpenAI writes the TLDR (`triage/brief.rs`, Responses API,
the classifier's model), with up to three replies and its own decision and
reason, in one strict-JSON answer. When a mailbox's queue loads, Triage names
its conversations' newest messages in the order it will show them
(`triage.briefsAhead`), and the backend reads them four at a time and keeps each
TLDR in the store (`briefs`, schema v6) by message id: read once, kept across
restarts, read again only when a newer message arrives. The conversation in
front goes first (`triage.brief`). Without an OpenAI key there is no TLDR. It
was Claude through agent jobs until then: one CLI job per conversation, started
only when it opened, which took seconds and kept nothing.

## Grounded replies

R12. Suggested replies (and chasers) are written with context beyond the thread:

| Source | Used for |
|---|---|
| **Calendars**, both tenants | Real availability: "Tuesday 14:00 or Wednesday 10:00 work" |
| **Odoo** | Client, quote, order and invoice status |
| **Past conversations** with the same people | Facts, tone, what was already agreed |
| **Hermes memory** (Obsidian vault) | Your notes on the client or project |
| **Your writing style** | Learned per recipient from the edits you make before sending |

The **style model** learns from the difference between the suggestion you chose
and what you actually sent, per recipient and per mailbox, so suggestions drift
towards your voice and need fewer edits.

## Voice

R16. Superwhisper already dictates into any focused text field, so the reply
editor takes dictation with no extra work. Triage adds:

- a **Revise** field under the reply: say or type an instruction ("shorter, and
  say Thursday works") and the suggestion is rewritten in place;
- a **mic** button beside each that focuses the field and starts dictation, if
  Superwhisper's CLI allows starting a recording (to verify; otherwise its own
  shortcut is used).

## Delegate

R10. *Delegate* hands a conversation to someone else to handle, a teammate or
Hermes's **Dale**, while the **ask stays visible to you** until it has been
handled.

### Delegate row

```
Delegate to:  [Sam ★] [Priya] [Dale] [Other…]
How:          [Reply & loop in ★] [Forward with a note]
┌ editor: "Adding Sam, who will get you the revised quote by Friday." ┐
[ Send · check back Thu ★ ]  [ Send · other… ]
```

- **Who.** Your team list (Settings → Team: name, address, what they usually
  handle) plus Dale. The suggestion ★ is learned from what you have delegated to
  whom before (by client, topic and mailbox).
- **How**, for a teammate:

| Mode | What is sent | When to use |
|---|---|---|
| **Reply & loop in** | A reply-all to the sender with the teammate added on Cc: "Adding Sam, who will take this from here." | The sender should know who is handling it |
| **Forward with a note** | A forward to the teammate only, with an instruction: "Can you handle this? She needs the revised quote by Friday. Please Cc me when you reply." | A private handoff; the sender does not see it |

- **The message is written for you** (handoff line, or instruction with the ask
  and deadline from the TLDR), edited inline or by voice, and **sent by your
  click**, with the check-back date set by the split Send button. Three clicks:
  Delegate, person, Send.
- **To Dale**, the row offers instructions instead of modes (see
  [Delegating to Dale](#delegating-to-dale)).

### Keeping sight of the ask

After delegating, the conversation stays in the Inbox, out of the queue, with
category `Delegated` and a follow-up flag due on the check-back date. A
**they owe** item goes into the [commitment ledger](#commitment-ledger): who,
what (the ask), for whom, by when.

The **Delegated** view lists every open handoff:

```
Delegated
 Sam    · Jane Doe (Acme, CLIENT) · revised quote      since Tue · due Thu · client waiting 26h
 Priya  · Bob (Fabrikam)          · contract redlines  since Mon · Priya replied, not yet answered
 Dale   · Odoo invoice question    · Ready to send
```

Omamail watches the conversation and the handoff for signs it is done:

| Sign | Result |
|---|---|
| The teammate replies to the sender on the thread (you are on it, by Cc) | Proposed done; one click confirms; the conversation is archived naked |
| The teammate replies to your forward ("done", "sent it") | Proposed done, with the AI's reading of their reply |
| The sender writes again, still waiting | Shown on the handoff; the client clock keeps running |
| Check-back date passes with no sign | Goes to Follow-ups with **Nudge teammate**, **Take back** (back to Needs you), **Extend**, **Done** |

The **client clock** keeps running on a delegated client conversation until the
client gets a reply from you or your teammate, so delegating never hides a
client who is waiting.

The ask also appears in the **morning brief** when it is due or overdue.

### Delegating to Dale

1. Choose Dale and an instruction:
   `[Find it in Odoo and answer] [Book a meeting] [Research and draft] [Other…]`.
   Nothing is sent to anyone at this point; the handoff goes to Hermes, not by
   email.
2. The conversation gets category `Delegated` and leaves the queue.
3. Dale does the work with its own tools (Odoo, calendar, the web, Obsidian).
4. Dale returns a reply text and a note on what it did. The conversation
   appears in **Ready to send** with that reply in the editor.
5. You read it, edit if needed, press Send (with follow-up). Archive, naked.

**Dale never sends the reply itself.** Today Hermes's own Microsoft 365 tools
can send mail, so delegated work needs a guard on the Hermes side: delegated
tasks return the reply to Omamail and must not call a send tool.

Delegate is also offered on Follow-ups (chase or deliver) and in the Commitments
view.

## The Triage screen

Commands are **buttons**. A session runs in this order:

```
┌─ Triage ─────────────────────────────────────────────────────────── [Exit] ─┐
│ [silverdale.us 41] [nickfoy.com 12] [meetmymap.com 3] [pinanga.com 0]       │
│ ─────────────────────────────────────────────────────────────────────────── │
│ 1 New senders (5)              Yes / Client / No per row                    │
│ 2 Confirm piles                                                             │
│    Noise (38)       [Accept all]   ▸ review                                 │
│    Digest (21)      [Accept all]   ▸ review                                 │
│    Receipts (9)     [Accept all]   ▸ review                                 │
│    Travel (2)       [Accept all]   ▸ review                                 │
│    Act (6)          [Accept all]   ▸ review                                 │
│    Watch (3)        [Accept all]   ▸ review                                 │
│ 3 Ready to send (2)             replies Dale prepared                       │
│ 4 Needs you (14)                one at a time, Priority order               │
│ 5 Follow-ups due (3) · Sent without follow-up (1)                           │
└─────────────────────────────────────────────────────────────────────────────┘
```

**Piles** (R08): a pile holds conversations the model decided with good but not
automatic confidence. *Accept all* applies the pile in one click. *Review* opens
it as a compact list, one row per conversation with its TLDR; clicking a row's
decision changes it before you accept. Every change is a correction the model
learns from.

**Needs you**, one conversation at a time:

```
│ CLIENT · waiting 26h   Jane Doe · "Q1 renewal"          4 messages · 2h ago │
│ TLDR  Jane asks: revised quote by Friday?   Changed: accepted 3-year term   │
│ Most recent message ▸ 3 earlier messages                                    │
│ Suggested: Reply (88%) "She needs the revised quote"                        │
│ [Noise] [Digest] [Reply ★] [Act] [Watch] [Delegate] [Skip]         [Undo]   │
│ └ Reply: [Suggestion 1 ★] [Suggestion 2] [Suggestion 3] [Blank]             │
│          ┌ editor ───────────────────────────────────────────┐ Revise: [🎤 ] │
│          [Send · Owe until Thu ★] [Send · no follow-up] [Send · other…]     │
```

- **Mailbox tabs** with counts; one click switches; each keeps its place.
- **Order within Needs you**: Priority (default), Oldest, Newest.
- **Second rows replace, they never pop up.** No dialogs, no OK.
- **Click counts**: Noise, Digest, Watch, Skip 1; Act 2; Reply 2 plus editing; a pile 1.
- **No waiting**: TLDRs, suggestions and reply texts for the next items are
  prepared in advance.
- **Undo** reverses decisions back through the run, piles included. A sent
  reply can be pulled back only within the outbox undo window.
- **Exit** ends the run. A reply in progress is kept locally, never in Drafts.

## Priority

Priority order puts **client mail first**, longest-waiting client first (see
[Client clocks](#client-response-clocks)), then the rest by predicted
importance.

- **One client list** for all mailboxes: domains, and single addresses for
  public mail domains. Seeded by hand, from the Screener (*Client*), and with
  *Mark as client* on the Triage screen.
- **Client domain learning** proposes additions with evidence ("Add acme.com?
  You replied to 14 of 16"); never added silently.
- **Odoo** can seed and sync the list from your customers.

## Client response clocks

R14. For each client conversation, the clock is the time since the client's
oldest message you have not answered.

- Shown on the item ("waiting 26h") and in the Needs you order.
- A response target (default 24 working hours; setting, optionally per client).
- Past the target: a desktop alert and a note to Dale, once per conversation.
- A weekly summary: median response time per client, and who waited longest.

### Built (phase 5 slice 2)

- The clock is working hours (Monday to Friday, 09:00–17:00 local) since the
  client's oldest message in the Inbox that you have not answered: a send of
  yours on the conversation after a message answers it, wherever you sent it
  from. The target is one working day (8 working hours).
- The item says "CLIENT · waiting 6 working hours", in red with "past one
  working day" once over; Priority puts the client waiting longest first.
- Past the target, the runner sends one desktop notification per conversation
  (until the client writes again).
- Not yet: a target per client, the note to Dale (phase 7), the weekly summary.

## Conversations

R04 needs a conversation key Omamail does not have for Microsoft 365 today: its
M365 provider reports each message as its own thread (`threadId` = message id in
`core/src/providers/m365/model.rs`). The fix is to add Graph's `conversationId`
to the row fields (`ROW_SELECT`) and report it as `threadId`.

- Queues hold conversations, keyed by account + `conversationId`.
- The most recent message is shown in full, earlier queued ones collapsed.
- A decision applies to every queued message of the conversation.
- The same message delivered to two of your mailboxes (same `internetMessageId`)
  is decided once and applied in both.

## Learning and confidence

**Day one: learn from history** (R09). On first run, the runner reads up to 12
months of each mailbox (setting) and turns your past behaviour into implicit
decisions:

| Past behaviour | Learned as |
|---|---|
| You replied | Reply (and the reply teaches your style) |
| Archived or deleted unread | Noise |
| Flagged | Act |
| Read, kept, no reply, sender recurs | Watch or FYI |
| You have corresponded with the sender | Screened in |

Implicit decisions weigh less than explicit ones, so your Triage decisions
quickly take over.

**Sender rules** are explicit and immediate: *Always Noise*, *Always Act*,
*Never automate*, *Client*. They come from one click on the Triage screen, from
the Screener, and from *Unsubscribe + Noise forever*. Rules beat the model and
count as 100% confidence.

**The model has two layers:**

1. **Local model (instant, private).** Features: sender and domain, client,
   sender rule, whether you replied before, your position (To / Cc / list), list
   headers, who started the thread, participants, mailbox, time, subject tokens,
   the TLDR's ask type. A multinomial logistic regression (or naive Bayes),
   retrained after each run; its strongest features become the reason line.
2. **AI judgment** for unsure cases and new senders: the configured AI provider
   (Claude, Codex or OpenCode) gets the conversation and your most similar past
   decisions, and answers decision, deadline and reason. The AI also writes
   TLDRs, replies, chasers and commitments.

**Confidence is measured, not claimed.** The log keeps what you actually chose
for every suggestion; shown confidence is calibrated against it per decision
type. 90% means about 90% of past suggestions at that level matched you.

**Cold start** is mostly gone thanks to history. A decision type still needs 30
explicit decisions before it can be fully automated (it can be piled before
that). Skip is never training data; Undo removes the undone decision.

### Built (phase 3)

- `core/src/triage/learn.rs` reads every received message in the store (about
  33,000 over 12 months on 2026-12-06), leaving out mail from your own four
  addresses. What teaches what: your Triage decision (weight 3) or a rule's
  (1); else replied (you wrote in the conversation after it), a kind or state
  category, flagged (Act), archived or deleted unread (Noise). Read-and-kept
  mail teaches nothing yet: "Watch or FYI" needs the views of phase 5.
- Features: sender address and domain, mailbox, To / Cc / neither, client,
  subject words (the `[EXTERNAL]` / `INTERNAL` tags are ignored). Multinomial
  naive Bayes, rebuilt in memory only when the store's messages or decisions
  change (about 0.8 s on the full history).
- Confidence: five-fold cross-validation by conversation, per decision and
  score band; shown only from ten samples. On the first real run: Noise right
  96% of the time, Reply 74%; Digest, Orders, Finance and Know too new to
  measure.
- Each queued conversation carries `suggestion {decision, confidence, score,
  reason}`. The screen stars the button and shows "Suggested: Noise · 94% ·
  14 of 15 from this sender went unread or to Noise" from 60%. Below that, or
  with nothing learned, OpenAI's decision and reason from the TLDR show
  instead ("OpenAI suggests: …"); the TLDR is given the same evidence line as
  history. What was suggested (and its confidence) is kept with each decision
  in `decisions.suggested` / `confidence`, so live accuracy can replace the
  cross-validated one when the thresholds of phase 4 need it.
- Client domain learning: *Rules & clients* lists up to ten domains you replied
  to in at least half of five or more conversations ("acme.com · you replied
  in 14 of 16 conversations") with **Add** and **Not a client**; the no's are
  kept in the app's settings (`triage.json`, `notClients`). Public mail
  services and your own domains are never proposed.

## Automation and pre-triage

R03, R08. The background runner triages new mail as it arrives. Each suggestion
lands in one of three bands, per decision type:

| Band | Default | What happens |
|---|---|---|
| **Automatic** | ≥ the threshold you set | Applied; listed in *Auto-triaged* for one-click reversal |
| **Pile** | ≥ 70% (setting) | Waits in its pile for *Accept all* |
| **Needs you** | below | One at a time |

```
Decision           Automate   Above   Pile from   Last 30 days at this threshold
Noise              [on ]      [92%]   [70%]       would have automated 211 of 260 · 3 you'd have changed
Digest             [on ]      [90%]   [70%]       would have automated 96 of 104 · 2 you'd have changed
Travel             [on ]      [90%]   [70%]       would have automated 14 of 15 · 0 you'd have changed
Receipt            [on ]      [90%]   [70%]       would have automated 63 of 66 · 1 you'd have changed
Act (+ deadline)   [off]      [95%]   [75%]       would have automated 18 of 74 · 1 you'd have changed
Watch              [off]      [90%]   [70%]       learning (12 of 30 decisions)
Reply              prepare    [90%]   —           opens with the reply written; you send
Sent follow-up     [on ]      [90%]   —           applied after a send without asking
Delegate           suggest    —       —           person, mode and message suggested; you send
Skip               —          —       —           never automated
```

- **Each threshold shows its consequence**, replayed over your last 30 days.
- **Exceptions are never automated away.** A cancelled flight or failed
  delivery always reaches you, whatever the thresholds.
- **Reply and Delegate are never automatic.** Reply prepares; Delegate is
  suggested and written, and a handoff to a teammate is an email you send. Sending stays yours.
- **Guard rails**: *Never automate* senders, and automation pauses itself for a
  decision type when its corrections over 7 days exceed what its threshold
  implies.

### Built (phase 4)

- **Bands.** Every queued conversation carries `band` (`auto`, `pile`, `you`),
  `exception`, `watched` and `trip` (`triage.queue`). Piles exist for the filing
  decisions only (Noise, Digest, Orders, Finance, Know, Travel, Watch); Reply,
  Act and Bill always wait for you, because they need words or a date.
- **Never automated:** new senders (the Screener comes first), clients, *Never
  automate* senders, new mail in a watched conversation, and exceptions.
- **The Triage view** runs Screener, then *Confirm piles* (Accept all, Review,
  *Not this*, *One at a time instead*), then Needs you. Review groups a pile by
  sender domain, largest first, each with *Accept* and *Not these*. One Undo takes back a
  whole Accept all. Exceptions and watched mail show a red line above the TLDR.
- **Settings** (*Rules & automation*): per decision, *Pile from* and *Automatic
  above* (steps of 1%) and an Automatic switch, each with what it would have
  done over the last 30 days. The replay uses the cross-validation's
  out-of-fold suggestions, so it is measured on mail the model had not learned
  from. Automatic starts **off** for every decision (2026-12-06).
- **Guard rail:** a decision pauses while the conversations you took back in
  7 days are at least 3 and more than twice what its threshold allows.
- **Runner** (`triage.run`): every 5 minutes while the app runs, and 30 s after
  it starts; it files by sender rule and automatic band, archives finished
  trips (keeping `Travel`), and reports exceptions (from known senders only: a
  stranger's "payment failed" is phishing's opening line) and watched mail
  once each, as desktop notifications that open Triage.
- **Auto-triaged** lists the last 7 days of rule and automatic filing, and of
  conversations filed because you had already replied, with Undo; an undo
  counts as a correction.
- **Store v3** (backed up to `triage.sqlite3.v2-backup` before the upgrade):
  `automation`, `notices`, `digests`, `digest_items`, `digest_votes`, `orders`,
  `trips`.
- **Starts at login** through `~/.local/bin/omamail-triage` (`nsh run` in this
  worktree) from `~/.config/hypr/autostart.lua`.

Not yet: Watch's two-line AI update in the notification (the snippet is shown),
Watch ending after 30 quiet days, the morning delivery notification, Digest
*Save* to Hermes (phase 7), and the Digest's unsubscribe suggestions.

### Classifier (OpenAI Decisions API, built)

Learning counts headers (sender, domain, your place, subject words) and never
reads the text, so it cannot tell an order from a promotion from the same shop.
With an OpenAI API key, each new conversation's newest message is read once by
the Decisions API (`POST /v1/decisions`, `gpt-6-luna`):

- What is sent: the sender, whether you are in To or Cc, whether the sender is a
  client, the subject and the first 2,000 characters of the text. One `choice`
  question over the 11 decisions; the answer is a decision with a probability.
- Each request also carries what you did with that sender and with everyone at
  their domain (conversations, replies, filed unread, your decisions), and your
  own rules in plain sentences (Rules & automation; a starter set until you
  write yours). Saving the rules reads the Inbox again with them.
- Examples of your own decisions go with it too (decisions you pressed, not
  undone, the latest per conversation): up to 4 on mail from that sender, or
  else their domain (not for public domains), each as sender, subject and
  decision; and, for every request, your latest 2 of each decision across all
  mail. Every decision you take is a new example from the next read on.
- Its answer is the suggestion (`by: "openai"`), and learning's stays beside it
  (`learned`): "OpenAI suggests: Orders · 93% · your history says Noise".
- Piles follow it, carefully, because its percentages are not measured: where
  learning agrees it piles at the decision's threshold; where they differ, only
  at 90% or more; and never when learning says Reply or you have written to the
  sender. Automatic filing needs learning to agree as well: nothing is filed on
  OpenAI's word alone. A conversation not yet read waits in Needs you
  rather than pile on learning's word; the queue says how many are being read,
  and `triage.rebands` brings verdicts in without moving the one in front.
- The runner reads new mail before it piles or files; opening Triage starts
  reading behind the queue.
- Verdicts are saved in the store (schema v4, `verdicts`), with a fingerprint
  of the model, its guide and your rules: a restart reads only new mail, and
  changed rules make the old verdicts unused. Verdicts for other rules or
  older than 60 days are dropped when new ones are saved; *Save rules* forgets
  them all.
- The key is checked with one small request, then kept in the system keyring
  (`CredentialKind::OpenAiKey`); only the backend reads it.
- Without a key, or when OpenAI fails, learning suggests alone, as before, and
  the queue says why.
- Not yet: OpenAI's probabilities are its own estimate, not measured on your
  decisions, so the thresholds' replay still describes learning. Each decision
  you take already keeps the suggestion it was shown, so they can be measured
  once there is enough.

## Daily Digest

R18. Newsletters, AI news and other reading go to one Digest you read at the end
of the day, instead of to the queue.

**What goes in.** Mail decided *Digest*: by sender rule (*Always Digest*), from
the Screener, from a pile, or one at a time. The model learns it like any other
decision; mail with `List-Id` / `List-Unsubscribe` headers that you neither reply
to nor act on is the typical candidate, and history bootstrap seeds it from the
newsletters you have kept reading.

**What happens to the mail.** On capture, the message's content is stored for
the Digest and the message is archived naked at once, so it never sits in the
Inbox.

**What you get.** At a set time (default 17:30, setting) the Digest is built:

```
Digest · Thu 5 Dec · 23 newsletters, 9 minutes
 AI
  ▸ Anthropic ships …          in 4 newsletters: The Batch, Ben's Bites, …   [Read more] [Save] [👍] [👎]
  ▸ EU AI Act guidance …       in 2 newsletters                               …
 Business & clients
  ▸ …
 Everything else (one line each)
 Unread for 30 days: Morning Brew, Product Hunt Daily          [Unsubscribe]
```

- **Grouped by topic**, not by newsletter, with the topics learned from what
  you read.
- **One story, one item.** The same story in five newsletters becomes one item
  listing its sources.
- **Each item** is a two- to four-line summary with links to the original
  articles (opened through Omamail's normal link handling, never fetched by the
  AI) and to the source emails.
- **Ranked by your interest.** 👍 / 👎, *Read more* and *Save* clicks train what
  comes first and what shrinks to one line.
- **Save** sends the item to Hermes's memory (the Obsidian vault), tagged.
- **Unsubscribe suggestions** for newsletters whose items you have not opened
  in 30 days, one click each.

**Built (phase 4).** A Digest decision keeps the newsletter's text and links
(`digest_items`). At 17:30 (or *Build now*) Claude groups them into topics and
stories in one job, with no tools and the text as data; links it gives that
were not in that story's newsletters are dropped. Topics you voted *More like
this* come first. The Digest view pages through the last 7 Digests; *Read
more* opens the first link through the reader's link check.

**Where you read it.** A Digest view in Omamail, opened by a desktop
notification at the set time; and (with Hermes) delivered to Dale so you can
read it on your phone. An audio version for listening is a possible extension.

**Safety.** Newsletter text is untrusted: it can contain instructions aimed at
an AI. The summarizer runs with **no tools at all** (it cannot act on mail,
open links or call Hermes) and its output is shown as plain text. Only links
that were in the original emails are offered, after Omamail's usual link
checks.

## Kinds of mail that file themselves

Digest, Travel and Orders & Receipts share one pattern: the mail needs no
reply, it is recognized mostly automatically, it lives in its own view or
service (TripIt for travel) rather than in the queue, and the few messages that *do* need you are pulled out as
exceptions.

**Recognition.** Besides the learned model and sender rules, these kinds use
the structured data many senders embed in their email (schema.org markup such as
`FlightReservation`, `LodgingReservation`, `Order` and `ParcelDelivery`, the same
data Gmail and Outlook use for their own travel and package cards), plus known
sender domains (airlines, hotels, Amazon, carriers). That makes them reliable
enough to automate early.

**Buttons.** Travel and Orders appear in the decision row when a message looks
like one (and in their own piles); otherwise they are under *More ▸*. The row
stays short, and the right button is there when it is needed.

**Exceptions** go to Needs you with a notification, whatever the automation
setting: a flight cancelled, delayed or changed; a gate change on the travel
day; a delivery failed or held; a payment declined; a refund or return problem.

More kinds can be added the same way later (for example *Bills to pay*, linked
to Odoo).

## Travel

R19. Trips are managed in **TripIt**, not in Omamail. Travel mail (booking
confirmations, itinerary changes, check-in reminders, boarding passes, hotel and
car rental mail) has to reach TripIt, then wait in the Inbox until its trip is
over.

**Getting it to TripIt: TripIt Inbox Sync.** TripIt connects to each mailbox
and reads travel mail itself (it supports Microsoft 365 work accounts). Omamail
sends nothing to TripIt, so the "only a human sends" rule holds with no
exception. Setup, once per mailbox: turn on Inbox Sync in TripIt (Account →
the address → Inbox Sync); approving TripIt in each tenant may need admin
consent. One-click or automatic forwarding to `plans@tripit.com` was considered
and not chosen.

**In the Inbox until the trip is over.** Travel mail gets category `Travel` and
stays in the Inbox (out of the queue), so it is on the phone at the airport. The
trip's end date is taken from the travel dates in its emails (the last
return flight, check-out or drop-off). The day after, every message of that
trip is archived naked. Mail with no recognizable date is archived 14 days after
it arrived (setting).

**Changes** (delay, cancellation, rebooking, gate change) are exceptions: a
notification and Needs you, with the TLDR saying what changed. TripIt picks them up
by Inbox Sync like the original booking.

**Built (phase 4).** A Travel decision reads the message's dates (ISO,
"12 Dec", "Dec 12th", a year inferred) and keeps the trip's end as the latest
from the day it arrived, within a year; with none, 14 days after it arrived.
A later dated message moves the end; the runner archives the trip's mail the
day after.

Omamail does not build its own trip view, calendar entries or check-in
reminders: TripIt does that.

## Orders & Receipts

R20. Receipts, order confirmations, order status, shipping and delivery
notifications.

**Orders, not messages.** Messages are grouped by merchant and order number,
so confirmation → shipped → out for delivery → delivered is one order with a
status line:

```
Orders & Receipts                                   [Orders] [Receipts] [Search]
 Arriving
  ▸ Amazon · USB-C dock              Out for delivery today   DPD 15501234
  ▸ B&H · Sony lens                  Shipped · due Tue        UPS 1Z…
 Delivered this week
  ▸ Apple · AirPods case             Delivered Mon
 Receipts
  ▸ Uber · £24.10 · 3 Dec            mailbox: silverdale.us   [Business]
```

- **Status** comes from the latest message of the order; the tracking number
  and carrier are extracted.
- **Every message is archived naked** as it arrives. The view is where these
  live; nothing waits in the Inbox.
- **Delivery today** can raise a morning notification (setting).
- **Receipts** are searchable by merchant, amount and date, and can be marked
  *Business*, with the mailbox as the first guess. A later step can send
  business receipts to Odoo as expenses.
- **Problems** (failed delivery, payment declined, refund issues) are
  exceptions: a notification and Needs you.

**Built (phase 4).** An Orders decision reads the merchant (sender name, else
domain), order number, status (ordered, shipped, out for delivery, delivered,
problem, cancelled, refunded, receipt), carrier and tracking number (UPS and
USPS by their number forms), the total and the expected day. The view groups
by merchant and order number (else conversation), status from the latest
message that says one. *Business* is a switch per order.

## Watch

A watched conversation stays in the Inbox with category `Watch`. On new mail:

1. The AI writes a two-line update.
2. Desktop notification with *Open*, *Reply*, *Stop watching*.
3. The same update to Hermes Dale (later phase).
4. If the new message needs you, it re-enters Needs you with that context.

Watch ends after 30 days without new mail (setting), or when you stop it.

## Architecture

```
        Triage screen (TSX)                 Hermes (Dale)
        src/features/triage/                │  delegate, brief, alerts
                 │                          │  MCP / CLI
                 ▼                          ▼
   ┌──────────────── omamail core (Rust) ─────────────────────────┐
   │ triage.* JSON-RPC methods + `omamail triage` CLI + MCP        │
   │ core/src/triage/                                              │
   │   queue        piles, Needs you, Screener, Sent, Follow-ups  │
   │   features     extraction; TLDR and ask type                  │
   │   model        local classifier, calibration, style model    │
   │   rules        sender rules, client list                      │
   │   ledger       commitments                                    │
   │   policy       bands, thresholds, guard rails                 │
   │   context      calendar, Odoo, past threads, Hermes memory    │
   │   store        SQLite                                         │
   │   runner       pre-triage, history bootstrap, Watch, clocks,  │
   │                naked-archive and follow-up sweeps, brief      │
   └───────────────┬───────────────────────────────────────────────┘
                   ▼
  M365 provider (Graph)  ·  AI providers (Claude/Codex/OpenCode)  ·  Odoo API
```

- **The engine lives in the Rust core.** The repo's rule is that Rust owns mail
  business logic and the TSX reaches it only through `src/backend/client.ts`.
  The app, the CLI and Hermes share one store and one model. The core already
  links SQLite (`rusqlite`), runs AI jobs (`core/src/agent/`) and watches
  mailboxes (`mail.watch`).
- **Background runner**: `omamail triage run` as a systemd user service. It
  never sends mail.
- **Hermes integration**: Omamail exposes `triage.*` over MCP and the CLI (so
  Hermes can read queues, the ledger and suggestions, and return delegated
  replies), and calls Hermes to start delegated tasks and to deliver the brief,
  Watch updates and clock alerts. The exact Hermes entry point (its API, a
  webhook, or a message to the Dale profile) is to be settled with the Hermes
  side. Agent decisions are recorded as agent decisions and do not train the
  model as yours. No agent-facing method sends mail.
- **Provider work (M365, Graph)**: `conversationId`; follow-up flags with due
  dates on Inbox and Sent Items; categories (`Act`, `Watch`, `Delegated`,
  `Waiting`, `Owe`, `Travel`) created in each mailbox's category list; clearing them
  before archive; reading Sent Items and history; calendar free/busy across
  mailboxes. Later: Teams chats; move to any folder (filing).
  `MailboxSettings.ReadWrite`, already granted, covers the category list.
- **Odoo**: read-only API access to partners, quotes, orders and invoices, with
  a key in the keyring.
- **Fork hygiene**: the generic provider additions go upstream as pull requests
  to huacnlee/omamail; triage stays in the fork, in new directories.

### Store and history import (built)

- The store is `~/.local/state/omamail/triage.sqlite3` (the platform state
  directory), mode 600, schema versioned by `PRAGMA user_version`
  (`core/src/triage/store.rs`). Tables: `messages` (header copy of past mail:
  thread, folder, date, from, to, cc, subject, snippet, read state, flag,
  categories), `history` (import progress per mailbox and folder), `decisions`,
  `sender_rules`, `clients`, `team`, `commitments`.
- `triage.history {accountId, months?, restart?}` imports Inbox, Sent Items,
  Archive and Deleted Items newest first back to the cut-off (12 months by
  default), about 20 seconds per call; call it again until `done`. It reads the
  mailbox only. `triage.historyStatus {}` lists every folder's progress.

### Triage screen, first slice (built)

- **Triage** in the sidebar and the app menu opens a page over the mail
  (`src/features/triage/`); Exit or Back returns. One tab per Microsoft 365
  mailbox with what waits in it; Newest or Oldest order; one conversation at a
  time: sender and subject with the decision buttons pinned above the newest
  message, shown by the app's own reader (`reader.hold`): the same Reader,
  Original and Plain modes and picture rules as the mail view, the invitation
  card and attachments, without the list's actions and without marking it read.
- **Earlier messages**: under the subject, "Show N earlier messages" lists the
  conversation's other messages the triage store holds (Inbox, Sent and Archive,
  from the history import and the queue), oldest first, "You" for your own.
  Choosing one opens it in the reader; "Back to the newest message" returns.
  Reply always answers the newest. `triage.conversation {accountId, threadId}`.
- Buttons: **Noise**, **Digest** (archived like Noise; the decision is kept for
  the Daily Digest, which is built in phase 4), **Know** (marked read and
  filed under `Know`; the decision waits for the Hermes link to save it to
  memory), **Orders** (filed under `Orders`; the decision is kept for the
  Orders & Receipts view, phase 4), **Finance** (filed under `Finance`),
  **Bill...** (Pay by: `Act` and `Finance` with a flag), **Act...** (the deadline row replaces the decision row:
  Today, Tomorrow, +2, This Week, Next Week, each with its day), **Watch**,
  **Travel**, **Skip**. **Undo** takes back the run's steps, last first.
- `triage.queue {accountId, order?}` reads the Inbox (up to its newest 1,000
  messages) and answers its conversations without a holding category, plus the
  deadline choices worked out in local time (17:00).
- `triage.decide {accountId, threadId, ids, decision, due?}` applies `noise`,
  `act`, `watch` or `travel` to the conversation's queued messages through
  `m365.modify` and records each message with its before-state in `decisions`.
  `triage.undo {accountId, decisionIds}` restores that state (Inbox, read
  state, categories, flag). A flag set in another time zone comes back in UTC
  at the same clock time.
- **Reply...** replaces the decision row with Reply / Reply all, the
  recipients the composer would use, and an editor; the signature and quote go
  below the text. **Send · Waiting until <Fri>** (the default follow-up),
  **Send · no follow-up**, and **Follow-up...** to choose Waiting or Owe and its
  day. The press sends through the mailbox's outbox with its undo window
  (`sendInlineReply` in the compose store); nothing goes to Drafts. Triage's
  Undo takes the reply back while the outbox holds it, and it reopens in the
  composer. When the outbox says it went, `triage.replied {accountId, threadId,
  ids, messageId, sentAt, followUp?}` archives the conversation naked (recorded
  as `reply`) and finds the copy in Sent, by the Message-ID Triage gave the
  reply or else by conversation, and gives it `Waiting` or `Owe` and a flag due
  on the day. A failed or uncertain send brings the conversation back. A reply
  being written is kept while the app runs, per conversation.
- Travel and Orders show on every conversation for now; showing them only
  when a message looks like one comes with the learning (phase 3).
- **Sender rules**: *Always...* replaces the row with "Always file mail from
  [this address | anyone at this domain] as Noise / Digest / Finance / Orders";
  choosing one saves the rule (`triage.rule {pattern, rule}`; the pattern is the
  address, or `@domain`) and files the conversation now. Undo takes back both,
  restoring any rule it replaced. When a queue is read, conversations whose
  newest sender has a rule (address first, else domain) come back apart
  (`ruled`) and are filed straight away as `decide {…, source: "rule"}`; a line
  says "Filed by your rules: N" with an Undo that puts them all back for this
  run. *Rules* in the title bar lists every rule, each with Remove (which
  changes nothing already filed). The store's `sender_rules` table took the new
  kinds in schema version 2.
- **Unsubscribe + Noise** shows when the newest message offers a one-click
  unsubscribe (RFC 8058 `List-Unsubscribe-Post`): it posts it through
  `public.unsubscribe` and does *Always Noise* for the address. Lists that only
  offer an email or a web page get no button (decided: web one-click only, never
  an email); *Always... Noise* still files their mail.
- **Invitations**: when the newest message is a meeting request
  (`m365.invitation`), a line above the buttons gives its day, time and place,
  what it clashes with in the calendar (busy time that overlaps, not the event
  itself), or "Nothing else in your calendar then", and any answer already
  given. **Accept**, **Tentative** and **Decline** come first in the row (Reply
  steps back from primary). Pressing one answers through Outlook's calendar
  (`m365.respond`: `POST /me/events/{id}/accept|tentativelyAccept|decline` with
  `sendResponse`, so the organiser gets Outlook's own response), then archives
  the conversation naked (decision `invite`). Undo brings the conversation back
  but cannot take the answer back, and says so. A cancelled meeting shows
  "Cancelled" and no answer buttons.
- **Priority** is the default order (Priority / Newest / Oldest): client
  conversations first, the one waiting longest first (by its earliest queued
  message), then the rest newest first until the learning can rank them. A
  client conversation shows "CLIENT · waiting 26h" (in days past 48 hours).
  This clock counts real hours from the earliest message still in the queue;
  working hours and "since your last answer" come with the client clocks
  (phase 5).
- **Client list**: *Mark as client* / *Not a client* beside the sender adds or
  removes their domain, or their address at a public mail service (Gmail,
  Outlook.com and similar). *Rules & clients* lists the clients with Remove and
  a field to add a domain or address by hand. `triage.client {sender | key,
  client}`, `triage.clients {}`; one list for all mailboxes.
- **Screener**: once a mailbox's past mail is imported, a conversation whose
  newest sender is new (no mail from them outside the Inbox in any mailbox,
  never written to, no sender rule, not a client) is flagged `screen`. While a
  mailbox has any, *New senders (N)* comes before the queue, one row per address
  (its first three subjects, and how many conversations) with
  **Yes** (rule `screened_in`; the conversation stays in the queue), **Client**
  (the same, plus the client list), **Digest** and **No** (rule `digest` or
  `noise` for the address, and their queued conversations here are filed now,
  one Undo for all of them). **Later** leaves them in the queue for this run. Unlike the
  design's *No*, there is no unsubscribe from the Screener row: the list
  headers are only known once a message is open.
- **TLDR and reply suggestions**: once the reader holds the newest message's
  text, Claude is asked once per conversation through the app's agent jobs
  (`agent.jobStart` with `provider: "claude"`: the CLI runs isolated, without
  tools or hooks, and the mail goes in the job's payload, never in argv). The
  newest message's text (up to 12,000 characters) and the earlier messages'
  snippets go with a fixed request for JSON `{ask, changed, replies}`. The job is
  read with `agent.jobShow` and then forgotten, so it does not stay in the
  assistant's list. "TLDR" shows the ask and "Changed: …"; the reply row shows
  up to three *Suggested* buttons that only fill the editor (recipients,
  account and Send stay Triage's own). Anything but the JSON asked for is no
  brief. Without Claude available, nothing shows. Not yet prepared in advance
  for the next conversations: the newest message's text is only read when it is
  in front.
- Not yet: voice, Delegate; piles and the session order (phases 3 and 4).

### Privacy

The store (decisions, rules, ledger, style model, client list) stays on this
machine. AI work sends conversation content to the AI provider Omamail is set
to use, as the existing assistant does; delegated work sends the conversation to
Hermes. With a key set, each new conversation's sender, subject and first 2,000
characters also go to OpenAI's Decisions API (see "Classifier"), with the
sender, subject and decision of a few of your past decisions as examples. The
commitment ledger sends the people, subject, date and first 4,000 characters
of your sends and of people's Inbox mail from the last 14 days to OpenAI's
Responses API, once per message; a reply you are writing in Triage is sent
too, after a pause in typing. The TLDR sends each queued conversation's newest
message (people, date, subject and first 12,000 characters), the earlier
messages' previews and the history line to the Responses API, once per message.
A setting can restrict AI work per mailbox.

## Phases

| Phase | Delivers | Requirements |
|---|---|---|
| 1. Groundwork | M365 `conversationId`, flags with due dates, categories, naked archive, Sent Items and history reading; triage store | R04, R07 |
| 2. Triage core | Triage screen and session order; mailbox tabs; Needs you with Priority/Oldest/Newest; client list (manual); decisions incl. Unsubscribe + Noise forever and Accept/Decline; deadlines; inline reply with split Send + follow-up; Undo; TLDR; AI reply suggestions; Screener; sender rules | R01, R04, R05, R13, R15, R17 (part) |
| 3. Learning | History bootstrap; local model; calibration; AI judgment; reason line; client domain learning | R02, R09 |
| 4. Pre-triage and filing kinds | Background runner; bands and piles with Accept all; Auto-triaged review; thresholds with replay; guard rails; Watch desktop notifications; Daily Digest; Travel to TripIt with archive after the trip; Orders & Receipts view; exceptions | R03, R08, R18, R19, R20 |
| 5. Outbox and commitments | Commitment ledger; Delegate to teammates (loop in, forward with a note), team list, Delegated view and done detection; Sent and Follow-ups queues; follow-ups for sends outside Triage; auto-clear on reply; Nudge/Extend/Done; Act, Watch, Follow-ups and Commitments views; client response clocks | R06, R11, R14 |
| 6. Grounded replies and voice | Calendar availability; past threads; Odoo; style model from edits; Revise field and mic; business receipts to Odoo | R12, R16, R19, R20 |
| 7. Hermes | MCP/CLI for Hermes; Delegate to Dale and Ready to send; Hermes send guard; morning brief; Watch updates, clock alerts and the Digest to Dale; Digest *Save* and Know to Hermes memory; Hermes memory as reply context | R10, R11 (brief), R18 (Hermes) |
| 8. Teams and filing | Teams chats in the queues; filing into folders | R17 |

Phase 2 was built on 2026-12-06, except the parts that need later phases: the
piles and the session order around them (phases 3 and 4), Delegate (phase 5),
voice, TLDRs prepared ahead of time, and client clocks in working hours
(phase 5). Phase 2 is usable on its own. Phase 4 was built on 2026-12-06 (see "Built
(phase 4)" under Automation and pre-triage). Phase 3 is early on purpose: history bootstrap is
what makes piles and automation useful within days rather than weeks.

## Decisions taken

- 2026-12-06: Incoming mail and piles are classified by OpenAI's Decisions API
  when a key is set; Claude keeps the writing (TLDRs, replies, Digest);
  learning stays as the instant fallback and must agree before anything is
  filed automatically.
- 2026-12-05: Act and Watch keep the conversation in the Inbox with a category
  (Act also gets the follow-up flag); views are built from categories and flags.
- 2026-12-05: Queue per mailbox with one-click switching; Priority by default
  (clients first), Oldest and Newest as options; one client list for all
  mailboxes, with client domain learning.
- 2026-12-05: Only a human presses Send. Replies are written and sent during
  Triage, never parked in Drafts. Agents and automation never send.
- 2026-12-05: Next Week means Friday of next week.
- 2026-12-05: After a reply is sent, the conversation is archived.
- 2026-12-05: Archived mail is naked.
- 2026-12-05: Every sent message gets a follow-up; Outbox management matters as
  much as Inbox management.
- 2026-12-05: Watch updates go to desktop notifications, then to Hermes Dale.
- 2026-12-05: Adopted all ten extensions: pre-triage piles, history bootstrap
  and sender rules, Delegate to Hermes, commitment ledger, grounded replies,
  Screener, client response clocks, TLDR, voice, and Unsubscribe / invitations
  / Teams.
- 2026-12-05: Travel reaches TripIt by TripIt Inbox Sync; Omamail never
  forwards travel mail.
- 2026-12-05: Delegate covers teammates as well as Dale: reply & loop in, or
  forward with a note; the ask stays tracked in a Delegated view until done.
- 2026-12-05: Added Travel and Orders & Receipts (grouped by order, archived on
  arrival). Trips live in TripIt; travel mail must reach TripIt and stays in the
  Inbox until its trip is completed, then is archived.
- 2026-12-06: For the rest of phase 2: the local triage store may be upgraded
  (schema version 2) for sender rules and the Screener; sender rules apply
  automatically when the queue loads, with a count and Undo; TLDRs and reply
  suggestions are written by Claude (the `claude` CLI on this machine);
  *Unsubscribe + Noise forever* uses web unsubscribe only, never an email.
- 2026-12-06: Archived mail keeps one **kind** category (`Finance`, `Orders`,
  `Know`, `Travel`); state categories and flags are still always removed.
  Added **Finance** (statements: filed, nothing to do) and **Bill** (Act and
  Finance with a pay-by date). The three new categories were added to all four
  mailboxes: Finance green (`preset4`), Orders brown (`preset2`), Know
  cranberry (`preset9`).
- 2026-12-06: The Receipt button is labelled **Orders**: it takes order
  confirmations and shipping notices as well as receipts.
- 2026-12-06: Added **Know**: save a conversation's information to Hermes's
  memory and archive it.
- 2026-12-06: Phase 4: piles only at first (automatic off until you turn it
  on per decision); the triage store goes to schema v3; the app starts at
  login so the runner works; the Digest is built at 17:30.
- 2026-12-06: Added **Done**: archive a conversation that needs nothing (a
  thanks, an FYI) without a category; learned apart from Noise, so a person's
  thank-you never teaches that their mail is noise.
- 2026-12-06: History no longer reads every unread archived message as Noise:
  one whose subject plainly names an order, shipment, receipt, trip or
  statement teaches Orders, Travel or Finance (about 280 of 7,335 here), and
  such a message is never put in the Noise pile.
- 2026-12-07: OpenAI's verdicts are saved in the triage store (schema v4), so
  a restart does not read the whole Inbox again. The suggested decision's
  button is highlighted instead of starred.
- 2026-12-07: Phase 5 answers: the follow-up types are Waiting and Owe; the
  client response target is 1 working day (8 working hours, Mon–Fri
  09:00–17:00); no teammates yet, so Delegate waits for Dale (phase 7). Phase 5
  is built in slices: follow-ups, client clocks, the commitment ledger.
- 2026-12-07: OpenAI is shown your own past decisions as examples (option 3 of
  four ways to teach it). "Not these" keeps its name. iOS is left for now; the
  Omarchy desktop app is the focus.
- 2026-12-08: Commitment ledger answers: read sent mail and people's mail
  (not Noise, Digest, Orders, Finance or the Screener), last 14 days; OpenAI
  extracts the promises; store schema v5 approved (backup
  `triage.sqlite3.v4-backup`); for sends outside Triage the ledger only
  suggests, nothing is flagged without you.
- 2026-12-05: Added the Daily Digest for newsletters and AI news, summarized
  by the AI for the end of the day.

## Open questions

1. **Hermes entry point.** How should Omamail hand a task to Dale and receive the
   result: a Hermes API or webhook, a message to the Dale profile, or Hermes
   polling Omamail's MCP? (Needs a look at the Hermes side.)
2. **Hermes send guard.** Agree that delegated tasks must be technically unable
   to send, not only instructed not to?
3. **Odoo.** Which Odoo instance holds your clients, and is a read-only API key
   acceptable?
4. **Client response target.** Is 24 working hours the right default?
5. **Follow-up types.** Are *Waiting on them* and *I owe them* the right two?
6. **Today's cut-off.** Is 17:00 right for the due times?
7. **Digest.** Is 17:30 the right time? Should it also come as audio?
8. **Business receipts.** Should business receipts go to Odoo as expenses?
9. **Team list.** Who are the teammates you delegate to, and in which mailboxes?
10. **Copilot.** Is Copilot's "Prioritize my inbox" turned on in either tenant? If
   so, we should make sure it and Triage do not fight over the same mail.
