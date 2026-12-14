// Feature entry: the shell imports only what this file exports.
//
// Triage (docs/TRIAGE.md, "The Triage screen"): a page over the mail that
// works through each mailbox's Inbox one conversation at a time. Commands
// are buttons. Act's deadlines and the Reply editor replace the decision row
// instead of popping up, and every step can be taken back with Undo (a reply
// only while the outbox still holds it).
import { effect, Scroll, signal, Text, untracked, View } from "nsh";
import { app, type AccountRef } from "../../app/store";
import { relativeTime } from "../../mail/listModel";
import {
  Button, cx, EmptyPane, Input, LINE, ListRow, TYPE, ListSkeleton, SegmentedControl, Tab, Tabs, TEXT, TextEditor,
} from "../../ui";
import { inlineReplyAddresses, type InlineReplyMode } from "../compose/store";
import { HeldReader, reader } from "../reader";
import {
  bySender, mailboxLabel, triage, triageAccounts, type Conversation, type Deadline, type FollowUp, type ClientSuggestion, type Invitation, type Order, type Suggestion, type Rule, type SenderRule, type ThreadMessage, senderPattern,
} from "./store";

import { pretriage, type TriageView } from "./pretriage";
import { AutoTriaged, Automation, Classifier, CommitmentsView, Digest, FollowUpsView, Orders, Piles } from "./views";

export { triage } from "./store";
export { startRunner } from "./pretriage";

const VIEWS: { value: TriageView; label: string }[] = [
  { value: "triage", label: "Triage" },
  { value: "followups", label: "Follow-ups" },
  { value: "commitments", label: "Commitments" },
  { value: "digest", label: "Digest" },
  { value: "orders", label: "Orders" },
  { value: "auto", label: "Auto-triaged" },
  { value: "settings", label: "Rules & automation" },
];

const ORDERS = [
  { value: "priority", label: "Priority" },
  { value: "newest", label: "Newest" },
  { value: "oldest", label: "Oldest" },
] as const;

const WEEKDAYS = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];

/** A deadline button's day: "Mon 8". */
export function deadlineDay(deadline: Deadline): string {
  const [y, m, d] = deadline.date.split("-").map(Number);
  const day = new Date(y, (m ?? 1) - 1, d ?? 1);
  return `${WEEKDAYS[day.getDay()]} ${day.getDate()}`;
}

function sender(c: Conversation): string {
  const name = c.from?.name?.trim() ?? "";
  const email = c.from?.email?.trim() ?? "";
  if (name && email && name.toLowerCase() !== email.toLowerCase()) return `${name} <${email}>`;
  return name || email || "Unknown sender";
}

/** How long a client has waited, in working hours (Mon–Fri 09:00–17:00), or working days past two. */
export function clockText(clock: { hours: number }): string {
  const hours = Math.max(0, clock.hours);
  return hours < 16 ? `waiting ${Math.round(hours)} working hours` : `waiting ${Math.floor(hours / 8)} working days`;
}

/** How long a client has waited: "waiting 26h", or in days past two. */
export function waited(since: string | undefined, now: Date): string {
  const at = since ? Date.parse(since) : NaN;
  if (Number.isNaN(at)) return "";
  const hours = Math.max(0, Math.floor((now.getTime() - at) / 3_600_000));
  return hours < 48 ? `waiting ${hours}h` : `waiting ${Math.floor(hours / 24)} days`;
}

function Header(props: { conversation: Conversation; position: string }) {
  const c = () => props.conversation;
  const when = () => relativeTime(new Date(c().date), new Date());
  return (
    <View testID="triage-item" class="gap-1">
      <View class="flex-row items-center gap-3">
        <If when={c().client === true}>
          <Text testID="triage-client" class={cx(TYPE.sm, c().clock?.over ? TEXT.danger : TEXT.accent, "font-semibold")}>
            {["CLIENT", c().clock ? clockText(c().clock!) : waited(c().oldest, new Date()), c().clock?.over ? "past one working day" : ""]
              .filter((p) => p !== "").join(" · ")}
          </Text>
        </If>
        <Text class={cx(TEXT.captionStrong, "flex-1")}>{sender(c())}</Text>
        <Button
          testID="triage-mark-client"
          variant="ghost"
          size="small"
          label={c().client ? "Not a client" : "Mark as client"}
          onPress={() => void triage.markClient(c(), !c().client)}
        />
        <Text class={TEXT.caption}>
          {`${c().count === 1 ? "1 message" : `${c().count} messages`} · ${when()} · ${props.position}`}
        </Text>
      </View>
      <Text testID="triage-subject" class={TEXT.subject}>{c().subject || "(no subject)"}</Text>
    </View>
  );
}

function who(message: ThreadMessage): string {
  if (message.folder === "sent") return "You";
  return message.from?.name?.trim() || message.from?.email?.trim() || "Unknown sender";
}

/** The conversation's earlier messages, folded under the subject: one opens in
 * the reader in place of the newest. */
function Earlier(props: { conversation: Conversation }) {
  const open = signal(false);
  effect(() => {
    props.conversation.threadId;
    untracked(() => open.set(false));
  });
  const thread = () => triage.earlier(props.conversation);
  const count = () => thread().earlier.length;
  const shown = () => triage.shown(props.conversation);
  return (
    <If when={thread().state === "ready" && count() > 0}>
      <View testID="triage-earlier" class="gap-1">
        <View class="flex-row items-center gap-2">
          <Button
            testID="triage-earlier-toggle"
            variant="ghost"
            size="small"
            label={`${open() ? "Hide" : "Show"} ${count() === 1 ? "1 earlier message" : `${count()} earlier messages`}`}
            onPress={() => open.set(!open())}
          />
          <If when={shown() !== props.conversation.latestId}>
            <Button
              testID="triage-newest"
              variant="ghost"
              size="small"
              label="Back to the newest message"
              onPress={() => triage.show(props.conversation, props.conversation.latestId)}
            />
          </If>
        </View>
        <If when={open()}>
          <Scroll class="max-h-[240px]">
            <Each of={thread().earlier} key={(m: ThreadMessage) => m.id}>
              {(m: () => ThreadMessage) => (
                <ListRow
                  testID={`triage-earlier-${m().id}`}
                  overline={who(m())}
                  time={relativeTime(m().date ? new Date(m().date!) : null, new Date())}
                  title={m().snippet || m().subject || "(no text)"}
                  selected={shown() === m().id}
                  onPress={() => triage.show(props.conversation, m().id)}
                />
              )}
            </Each>
          </Scroll>
        </If>
      </View>
    </If>
  );
}

/** The follow-up a reply is sent with unless another is chosen: waiting on
 * them until Friday, or next Friday when this one is under two working days away. */
export function defaultFollowUp(deadlines: Deadline[]): FollowUp | null {
  const at = (id: string) => deadlines.find((d) => d.id === id);
  const week = at("thisWeek");
  const soon = at("plus2");
  const chosen = (week && soon && week.date < soon.date ? at("nextWeek") : week ?? at("nextWeek"))
    ?? deadlines[deadlines.length - 1];
  return chosen ? { kind: "waiting", due: chosen.due } : null;
}

function followUpLabel(followUp: FollowUp, deadlines: Deadline[]): string {
  const day = deadlines.find((d) => d.due === followUp.due);
  const when = day ? deadlineDay(day) : new Date(followUp.due).toDateString();
  return `${followUp.kind === "waiting" ? "Waiting until" : "Owe them by"} ${when}`;
}

const REPLY_MODES = [
  { value: "reply", label: "Reply" },
  { value: "replyAll", label: "Reply all" },
] as const;

const FOLLOW_KINDS = [
  { value: "waiting", label: "Waiting on them" },
  { value: "owe", label: "I owe them" },
] as const;

/** A suggestion's button: its opening words. */
export function suggestionLabel(text: string): string {
  const line = text.replace(/\s+/g, " ").trim();
  return line.length > 48 ? line.slice(0, 47).trimEnd() + "…" : line;
}

/**
 * The TLDR: what the sender wants, and what changed, read by OpenAI ahead of
 * you. It is often read instead of the message, so it is set at title size,
 * second only to the subject.
 */
function Tldr(props: { conversation: Conversation }) {
  effect(() => {
    const c = props.conversation;
    untracked(() => triage.requestBrief(c));
  });
  const state = () => triage.brief(props.conversation);
  return (
    <If when={state() !== null && state()!.state !== "off"}>
      <View testID="triage-tldr" class="flex-row flex-wrap items-baseline gap-x-3 gap-y-1">
        <Text class={cx(TYPE.md, TEXT.accent, "font-semibold")}>TLDR</Text>
        <If when={state()!.state === "loading"}>
          <Text class={TEXT.caption}>OpenAI is reading the conversation...</Text>
        </If>
        <If when={state()!.state === "error"}>
          <Text class={TEXT.caption}>No summary this time</Text>
        </If>
        <If when={state()!.state === "ready"}>
          <Text testID="triage-tldr-ask" class={TEXT.title}>{state()!.brief!.ask}</Text>
          <If when={state()!.brief!.changed !== ""}>
            <Text class={cx(TYPE.body, TEXT.secondary)}>{`Changed: ${state()!.brief!.changed}`}</Text>
          </If>
        </If>
      </View>
    </If>
  );
}

/** The addresses in a "Name <a@b>, c@d" line. */
export function addressList(line: string): string[] {
  return line.split(",").map((part) => (part.match(/<([^>]+)>/)?.[1] ?? part).trim()).filter((a) => a.includes("@"));
}

/** How long typing pauses before the ledger reads the reply for a promise. */
const DRAFT_READ_MS = 1500;

function ReplyRow(props: { conversation: Conversation; deadlines: Deadline[]; onClose: () => void }) {
  const mode = signal<InlineReplyMode>("reply");
  const picking = signal(false);
  const sending = signal(false);
  const chosen = signal<FollowUp | null>(defaultFollowUp(props.deadlines));
  // Once you choose a follow-up yourself, what the ledger reads in the reply no longer changes it.
  const picked = signal(false);
  const fromDraft = signal<string | null>(null);
  let reading = 0;
  effect(() => {
    const text = triage.draft(props.conversation);
    untracked(() => {
      const mine = ++reading;
      if (picked() || text.trim().length < 20) return;
      setTimeout(() => {
        if (mine !== reading || untracked(() => picked())) return;
        const to = addressList(untracked(() => addresses()?.to ?? ""));
        void triage.draftCommitment(text, to, props.conversation.subject).then((found) => {
          if (mine !== reading || untracked(() => picked())) return;
          if (found) {
            chosen.set({ kind: found.kind, due: found.due ?? defaultFollowUp(props.deadlines)?.due ?? "" });
            fromDraft.set(found.what);
          } else if (untracked(() => fromDraft()) !== null) {
            chosen.set(defaultFollowUp(props.deadlines));
            fromDraft.set(null);
          }
        });
      }, DRAFT_READ_MS);
    });
  });
  const choose = (followUp: FollowUp) => {
    picked.set(true);
    fromDraft.set(null);
    chosen.set(followUp);
  };
  const addresses = () => {
    const summary = reader.summary();
    return triage.canReply(props.conversation) && summary
      ? inlineReplyAddresses(triage.accountId(), summary, mode())
      : null;
  };
  const recipients = () => {
    const a = addresses();
    if (!a) return "Opening the message...";
    return a.cc ? `To ${a.to} · Cc ${a.cc}` : `To ${a.to}`;
  };
  const ready = () => !sending() && triage.canReply(props.conversation) && triage.draft(props.conversation).trim() !== "";
  const send = async (followUp: FollowUp | null) => {
    sending.set(true);
    const ok = await triage.reply(mode(), followUp);
    sending.set(false);
    if (ok) props.onClose();
  };
  return (
    <View testID="triage-reply" class="gap-2">
      <View class="flex-row items-center gap-3">
        <SegmentedControl label="Reply to" options={REPLY_MODES} value={mode()} onChange={(m: InlineReplyMode) => mode.set(m)} />
        <Text testID="triage-reply-to" class={cx(TEXT.caption, "flex-1")}>{recipients()}</Text>
      </View>
      <If when={(triage.brief(props.conversation)?.brief?.replies.length ?? 0) > 0}>
        <View testID="triage-suggestions" class="flex-row flex-wrap items-center gap-2">
          <Text class={TEXT.caption}>Suggested</Text>
          <Each of={triage.brief(props.conversation)!.brief!.replies} key={(r: string) => r}>
            {(r: () => string, i: () => number) => (
              <Button
                testID={`triage-suggestion-${i()}`}
                size="small"
                label={suggestionLabel(r())}
                onPress={() => triage.setDraft(props.conversation, r())}
              />
            )}
          </Each>
        </View>
      </If>
      <TextEditor
        testID="triage-reply-text"
        label="Reply"
        size="message"
        minHeight={120}
        autoFocus
        placeholder="Write your reply"
        value={triage.draft(props.conversation)}
        onChange={(text) => triage.setDraft(props.conversation, text)}
      />
      <Text class={TEXT.caption}>Your signature and the quoted message go below your text.</Text>
      <View class="flex-row flex-wrap items-center gap-2">
        <If when={chosen()}>
          {(f: () => FollowUp) => (
            <Button
              testID="triage-send"
              variant="primary"
              label={`Send · ${followUpLabel(f(), props.deadlines)}`}
              disabled={!ready()}
              loading={sending()}
              onPress={() => void send(f())}
            />
          )}
        </If>
        <Button testID="triage-send-plain" label="Send · no follow-up" disabled={!ready()} onPress={() => void send(null)} />
        <Button testID="triage-follow-up" variant="ghost" label="Follow-up..." onPress={() => picking.set(!picking())} />
        <Button testID="triage-reply-cancel" variant="ghost" label="Cancel" onPress={() => props.onClose()} />
      </View>
      <If when={fromDraft() !== null}>
        <Text testID="triage-follow-from-draft" class={TEXT.caption}>{`Follow-up read from your reply: ${fromDraft()}`}</Text>
      </If>
      <If when={picking()}>
        <View testID="triage-follow-ups" class="flex-row flex-wrap items-center gap-2">
          <SegmentedControl
            label="Follow-up"
            options={FOLLOW_KINDS}
            value={chosen()?.kind ?? "waiting"}
            onChange={(kind: FollowUp["kind"]) => choose({ kind, due: chosen()?.due ?? defaultFollowUp(props.deadlines)?.due ?? "" })}
          />
          <Each of={props.deadlines} key={(d: Deadline) => d.id}>
            {(d: () => Deadline) => (
              <Button
                testID={`triage-follow-${d().id}`}
                label={`${d().label} · ${deadlineDay(d())}`}
                onPress={() => {
                  choose({ kind: chosen()?.kind ?? "waiting", due: d().due });
                  picking.set(false);
                }}
              />
            )}
          </Each>
        </View>
      </If>
    </View>
  );
}

function clock(at: string | null): string {
  if (!at) return "";
  return new Date(at).toLocaleTimeString(undefined, { hour: "2-digit", minute: "2-digit" });
}

function when(invitation: Invitation): string {
  if (!invitation.start) return "";
  const start = new Date(invitation.start);
  const day = start.toLocaleDateString(undefined, { weekday: "short", day: "numeric", month: "short" });
  return invitation.allDay ? `${day}, all day` : `${day} ${clock(invitation.start)}–${clock(invitation.end)}`;
}

/** A clash is a warning: caption size, in the danger colour. */
const TEXT_CLASH = cx(TYPE.sm, TEXT.danger);

const ANSWERED: Record<string, string> = { accept: "accepted", tentative: "said maybe to", decline: "declined" };

/** What the invitation in front is, and what it clashes with. */
function InvitationLine(props: { invitation: Invitation }) {
  const i = () => props.invitation;
  const clashes = () => i().clashes.map((c) => `${c.subject || "(busy)"} ${clock(c.start)}`).join(", ");
  return (
    <View testID="triage-invitation" class="gap-1">
      <Text class={TEXT.captionStrong}>
        {i().cancelled
          ? `Cancelled: ${i().subject}`
          : [`Invitation: ${when(i())}`, i().location].filter((part) => part !== "").join(" · ")}
      </Text>
      <If when={!i().cancelled && i().clashes.length > 0}>
        <Text testID="triage-clashes" class={TEXT_CLASH}>{`Clashes with ${clashes()}`}</Text>
      </If>
      <If when={!i().cancelled && i().clashes.length === 0}>
        <Text class={TEXT.caption}>Nothing else in your calendar then</Text>
      </If>
      <If when={i().response !== "none"}>
        <Text class={TEXT.caption}>{`You already ${ANSWERED[i().response] ?? "answered"} this`}</Text>
      </If>
    </View>
  );
}

function Decisions(props: { conversation: Conversation; deadlines: Deadline[] }) {
  // Act and Reply ask for more in the same place: the row is replaced, never covered.
  const row = signal<"decide" | "act" | "bill" | "reply" | "always">("decide");
  const scope = signal<"address" | "domain">("address");
  effect(() => {
    props.conversation.threadId;
    untracked(() => {
      row.set("decide");
      scope.set("address");
    });
  });
  const suggestion = () => triage.suggested(props.conversation);
  // The suggested decision's button is the highlighted one. With no suggestion
  // Reply is; an open invitation keeps the highlight on Accept.
  const lead = (decision: string) =>
    !invitationOpen(props.conversation) && (suggestion()?.decision ?? "reply") === decision ? "primary" : "default";
  const act = (due: string) => {
    const decision = row() === "bill" ? "bill" : "act";
    row.set("decide");
    triage.decide(decision, due);
  };
  return (
    <View>
      <If when={row() === "decide" && triage.invitation(props.conversation) !== null}>
        <View class="pb-2">
          <InvitationLine invitation={triage.invitation(props.conversation)!} />
        </View>
      </If>
      <If when={row() === "decide" && suggestion() !== null}>
        <Text testID="triage-suggested" class={cx(TEXT.caption, "pb-2")}>{suggestionLine(suggestion()!, props.conversation.learned)}</Text>
      </If>
      <If when={row() === "decide"}>
        <View testID="triage-decisions" class="flex-row flex-wrap items-center gap-2">
          <If when={invitationOpen(props.conversation)}>
            <Button
              testID="triage-accept"
              variant="primary"
              label="Accept"
              disabled={triage.answering(props.conversation)}
              onPress={() => void triage.respond("accept")}
            />
            <Button testID="triage-tentative" label="Tentative" disabled={triage.answering(props.conversation)} onPress={() => void triage.respond("tentative")} />
            <Button testID="triage-decline" label="Decline" disabled={triage.answering(props.conversation)} onPress={() => void triage.respond("decline")} />
          </If>
          <Button
            testID="triage-reply-open"
            variant={lead("reply")}
            label="Reply..."
            onPress={() => {
              // A reply answers the newest message, so that is the one shown.
              triage.show(props.conversation, props.conversation.latestId);
              row.set("reply");
            }}
          />
          <Button testID="triage-act" variant={lead("act")} label="Act..." onPress={() => row.set("act")} />
          <Button testID="triage-done" variant={lead("done")} label="Done" onPress={() => triage.decide("done")} />
          <Button testID="triage-noise" variant={lead("noise")} label="Noise" onPress={() => triage.decide("noise")} />
          <Button testID="triage-digest" variant={lead("digest")} label="Digest" onPress={() => triage.decide("digest")} />
          <Button testID="triage-know" variant={lead("know")} label="Know" onPress={() => triage.decide("know")} />
          <Button testID="triage-watch" variant={lead("watch")} label="Watch" onPress={() => triage.decide("watch")} />
          <Button testID="triage-travel" variant={lead("travel")} label="Travel" onPress={() => triage.decide("travel")} />
          <Button testID="triage-order" variant={lead("order")} label="Orders" onPress={() => triage.decide("order")} />
          <Button testID="triage-finance" variant={lead("finance")} label="Finance" onPress={() => triage.decide("finance")} />
          <Button testID="triage-bill" variant={lead("bill")} label="Bill..." onPress={() => row.set("bill")} />
          <If when={triage.canUnsubscribe(props.conversation)}>
            <Button testID="triage-unsubscribe" label="Unsubscribe + Noise" onPress={() => triage.unsubscribe()} />
          </If>
          <Button testID="triage-always" label="Always..." onPress={() => row.set("always")} />
          <Button testID="triage-skip" variant="ghost" label="Skip" onPress={() => triage.skip()} />
        </View>
      </If>
      <If when={row() === "always"}>
        <View testID="triage-always-row" class="flex-row flex-wrap items-center gap-2">
          <Text class={TEXT.caption}>Always file mail from</Text>
          <SegmentedControl
            label="Whose mail"
            options={[
              { value: "address", label: senderPattern(props.conversation, "address") || "this sender" },
              { value: "domain", label: `anyone at ${senderPattern(props.conversation, "domain").slice(1) || "this domain"}` },
            ]}
            value={scope()}
            onChange={(value: "address" | "domain") => scope.set(value)}
          />
          <Text class={TEXT.caption}>as</Text>
          <Each of={RULES} key={(r: { value: Rule; label: string }) => r.value}>
            {(r: () => { value: Rule; label: string }) => (
              <Button
                testID={`triage-always-${r().value}`}
                label={r().label}
                onPress={() => {
                  row.set("decide");
                  triage.always(r().value, scope());
                }}
              />
            )}
          </Each>
          <Button testID="triage-always-cancel" variant="ghost" label="Cancel" onPress={() => row.set("decide")} />
        </View>
      </If>
      <If when={row() === "act" || row() === "bill"}>
        <View testID="triage-deadlines" class="flex-row flex-wrap items-center gap-2">
          <Text class={TEXT.caption}>{row() === "bill" ? "Pay by" : "Act by"}</Text>
          <Each of={props.deadlines} key={(d: Deadline) => d.id}>
            {(d: () => Deadline) => (
              <Button
                testID={`triage-due-${d().id}`}
                label={`${d().label} · ${deadlineDay(d())}`}
                onPress={() => act(d().due)}
              />
            )}
          </Each>
          <Button testID="triage-act-cancel" variant="ghost" label="Cancel" onPress={() => row.set("decide")} />
        </View>
      </If>
      <If when={row() === "reply"}>
        <ReplyRow conversation={props.conversation} deadlines={props.deadlines} onClose={() => row.set("decide")} />
      </If>
    </View>
  );
}

const DECISION_NAMES: Record<string, string> = {
  reply: "Reply", done: "Done", noise: "Noise", digest: "Digest", know: "Know", order: "Orders", finance: "Finance",
  act: "Act", bill: "Bill", watch: "Watch", travel: "Travel",
};

/**
 * "Suggested: Noise · 94% · 14 of 15 from this sender went unread or to Noise", or, once OpenAI
 * has read it, "OpenAI suggests: Orders · 93% · your history says Noise".
 */
export function suggestionLine(s: Suggestion, learned?: Suggestion | null): string {
  const name = DECISION_NAMES[s.decision] ?? s.decision;
  if (s.by === "openai") {
    const history = !learned?.decision
      ? ""
      : learned.decision === s.decision
        ? "your history agrees"
        : `your history says ${DECISION_NAMES[learned.decision] ?? learned.decision}`;
    const sure = s.confidence === null ? "" : `${Math.round(s.confidence * 100)}%`;
    return ["OpenAI suggests: " + name, sure, history].filter((p) => p !== "").join(" · ");
  }
  if (s.by === "tldr") return ["OpenAI suggests: " + name, s.reason].filter((p) => p !== "").join(" · ");
  const sure = s.confidence === null ? "" : `${Math.round(s.confidence * 100)}%`;
  return ["Suggested: " + name, sure, s.reason].filter((p) => p !== "").join(" · ");
}

/** An invitation still to answer: it comes first, and Reply steps back. */
function invitationOpen(conversation: Conversation): boolean {
  const invitation = triage.invitation(conversation);
  return invitation !== null && !invitation.cancelled;
}

const RULES: { value: Rule; label: string }[] = [
  { value: "noise", label: "Noise" },
  { value: "digest", label: "Digest" },
  { value: "finance", label: "Finance" },
  { value: "order", label: "Orders" },
];

const OTHER_RULES: Record<string, string> = {
  screened_in: "Let in", screened_out: "Kept out", act: "Act", never_automate: "Never automate",
};

function ruleLabel(rule: string): string {
  return RULES.find((r) => r.value === rule)?.label ?? OTHER_RULES[rule] ?? rule;
}

/** The most subjects a new sender's row lists. */
const SCREEN_SUBJECTS = 3;

/** New senders, before the queue, one row each: let them in, or file their mail for good. */
function Screener(props: { accountId: string; waiting: Conversation[] }) {
  const senders = () => bySender(props.waiting);
  return (
    <Scroll testID="triage-screener" class="flex-1">
      <View class="px-6 py-4 gap-3">
        <View class="flex-row items-center gap-3">
          <Text class={cx(TEXT.title, "flex-1")}>{`New senders (${senders().length})`}</Text>
          <Button testID="triage-screen-later" variant="ghost" label="Later" onPress={() => triage.screenLater(props.accountId)} />
        </View>
        <Text class={TEXT.caption}>
          You have never had mail from these addresses or written to them. Your answer covers everything from that
          address. Yes lets it into the queue; Client also adds the sender to the client list; Digest and No file it now
          and from now on.
        </Text>
        <Each of={senders()} key={(s: { key: string; conversations: Conversation[] }) => s.key}>
          {(s: () => { key: string; conversations: Conversation[] }) => {
            const first = () => s().conversations[0];
            const more = () => s().conversations.length - SCREEN_SUBJECTS;
            return (
              <View testID={`triage-screen-${first().threadId}`} class={cx("flex-row items-center gap-3 py-2 border-b", LINE.divider)}>
                <View class="flex-1 gap-1">
                  <Text class={TEXT.captionStrong}>
                    {s().conversations.length > 1 ? `${sender(first())} · ${s().conversations.length} conversations` : sender(first())}
                  </Text>
                  <Each of={s().conversations.slice(0, SCREEN_SUBJECTS)} key={(c: Conversation) => c.threadId}>
                    {(c: () => Conversation) => <Text class={TEXT.body}>{c().subject || "(no subject)"}</Text>}
                  </Each>
                  <If when={more() > 0}>
                    <Text class={TEXT.caption}>{`and ${more()} more`}</Text>
                  </If>
                </View>
                <Button testID={`triage-screen-yes-${first().threadId}`} label="Yes" onPress={() => triage.screen(first(), "yes")} />
                <Button testID={`triage-screen-client-${first().threadId}`} label="Client" onPress={() => triage.screen(first(), "client")} />
                <Button testID={`triage-screen-digest-${first().threadId}`} label="Digest" onPress={() => triage.screen(first(), "digest")} />
                <Button testID={`triage-screen-no-${first().threadId}`} label="No" onPress={() => triage.screen(first(), "no")} />
              </View>
            );
          }}
        </Each>
      </View>
    </Scroll>
  );
}

/** What the sender rules filed in this mailbox, with a way to take it all back. */
function RuleRunLine() {
  const run = () => triage.ruleRun(triage.accountId());
  return (
    <If when={run() !== null}>
      <View testID="triage-rule-run" class={cx("flex-row items-center gap-3 px-6 py-2 border-b", LINE.divider)}>
        <Text class={cx(TEXT.caption, "flex-1")}>
          {run()!.state === "filing"
            ? `Filing by your rules: ${run()!.filed}...`
            : `Filed by your rules: ${run()!.filed}${run()!.failed > 0 ? ` (${run()!.failed} could not be filed and stay in the Inbox)` : ""}`}
        </Text>
        <If when={run()!.state === "done" && run()!.filed > 0}>
          <Button testID="triage-rule-run-undo" size="small" variant="ghost" label="Undo" onPress={() => void triage.undoRuleRun(triage.accountId())} />
        </If>
      </View>
    </If>
  );
}

/** The client list: every entry with Remove, and a field to add one by hand. */
function ClientsSection() {
  const found = () => triage.clients();
  const typed = signal("");
  const invalid = signal(false);
  const add = async () => {
    const key = typed().trim();
    if (key === "") return;
    const ok = await triage.addClient(key);
    invalid.set(!ok);
    if (ok) typed.set("");
  };
  return (
    <View testID="triage-clients" class="gap-2">
      <Text class={TEXT.title}>Clients</Text>
      <Text class={TEXT.caption}>
        Their mail comes first in Priority order, the client waiting longest first. A domain covers everyone there; mail
        services anyone can use (Gmail, Outlook.com) are kept as one address.
      </Text>
      <View class="flex-row items-center gap-2">
        <View class="flex-1">
          <Input
            testID="triage-client-add-text"
            value={typed()}
            placeholder="acme.com, or jane@gmail.com"
            accessibilityLabel="Client domain or address"
            invalid={invalid()}
            onChange={(e) => {
              typed.set(e.value);
              invalid.set(false);
            }}
            onSubmit={() => void add()}
          />
        </View>
        <Button testID="triage-client-add" label="Add client" disabled={typed().trim() === ""} onPress={() => void add()} />
      </View>
      <If when={invalid()}>
        <Text class={TEXT_CLASH}>That is not a domain or an email address.</Text>
      </If>
      <If when={triage.clientSuggestions().length > 0}>
        <View testID="triage-client-suggestions" class="gap-1 pb-2">
          <Text class={TEXT.section}>Suggested from your history</Text>
          <Each of={triage.clientSuggestions()} key={(c: ClientSuggestion) => c.key}>
            {(c: () => ClientSuggestion) => (
              <View testID={`triage-client-suggestion-${c().key}`} class={cx("flex-row items-center gap-3 py-2 border-b", LINE.divider)}>
                <Text class={cx(TEXT.body, "flex-1")}>
                  {`${c().key} · you replied in ${c().replied} of ${c().threads} conversations`}
                </Text>
                <Button
                  testID={`triage-client-accept-${c().key}`}
                  size="small"
                  label="Add"
                  onPress={() => void triage.addClient(c().key)}
                />
                <Button
                  testID={`triage-client-dismiss-${c().key}`}
                  size="small"
                  variant="ghost"
                  label="Not a client"
                  onPress={() => triage.dismissClient(c().key)}
                />
              </View>
            )}
          </Each>
        </View>
      </If>
      <If when={found().state === "ready" && found().clients.length === 0}>
        <Text testID="triage-clients-empty" class={TEXT.body}>No clients yet. Use Mark as client on a conversation, or add one here.</Text>
      </If>
      <Each of={found().clients} key={(c: { key: string; name: string }) => c.key}>
        {(c: () => { key: string; name: string }) => (
          <View testID={`triage-client-${c().key}`} class={cx("flex-row items-center gap-3 py-2 border-b", LINE.divider)}>
            <Text class={cx(TEXT.body, "flex-1")}>{c().name ? `${c().name} (${c().key})` : c().key}</Text>
            <Button
              testID={`triage-client-remove-${c().key}`}
              size="small"
              variant="ghost"
              label="Remove"
              onPress={() => void triage.removeClient(c().key)}
            />
          </View>
        )}
      </Each>
    </View>
  );
}

/** Every sender rule, each with a way to remove it. */
function RulesPane() {
  const found = () => triage.rules();
  return (
    <Scroll testID="triage-rules" class="flex-1">
      <View class="px-6 py-4 gap-3">
        <Classifier />
        <View class="pt-4" />
        <Automation />
        <View class="pt-4" />
        <ClientsSection />
        <Text class={cx(TEXT.title, "pt-4")}>Sender rules</Text>
        <Text class={TEXT.caption}>
          Mail from these senders is filed without you when Triage reads the Inbox. Removing a rule changes nothing already filed.
        </Text>
        <If when={found().state === "loading" || found().state === "idle"}>
          <ListSkeleton testID="triage-rules-loading" />
        </If>
        <If when={found().state === "error"}>
          <Text class={TEXT.caption}>The rules could not be read.</Text>
        </If>
        <If when={found().state === "ready" && found().rules.length === 0}>
          <Text testID="triage-rules-empty" class={TEXT.body}>No rules yet. Use Always... on a conversation to add one.</Text>
        </If>
        <View>
          <Each of={found().rules} key={(r: SenderRule) => r.pattern}>
            {(r: () => SenderRule) => (
              <View testID={`triage-rule-${r().pattern}`} class={cx("flex-row items-center gap-3 py-2 border-b", LINE.divider)}>
                <Text class={cx(TEXT.body, "flex-1")}>
                  {r().pattern.startsWith("@") ? `Anyone at ${r().pattern.slice(1)}` : r().pattern}
                </Text>
                <Text class={TEXT.caption}>{ruleLabel(r().rule)}</Text>
                <Button
                  testID={`triage-rule-remove-${r().pattern}`}
                  size="small"
                  variant="ghost"
                  label="Remove"
                  onPress={() => void triage.removeRule(r().pattern)}
                />
              </View>
            )}
          </Each>
        </View>
      </View>
    </Scroll>
  );
}

function Body() {
  const q = () => triage.queue(triage.accountId());
  const total = () => q().conversations.length;
  return (
    <View class="flex-1">
      <RuleRunLine />
      <If when={q().state === "loading"}>
        <View class="p-6">
          <ListSkeleton testID="triage-loading" />
        </View>
      </If>
      <If when={q().state === "error"}>
        <EmptyPane
          testID="triage-error"
          tone="danger"
          icon="error"
          title="This Inbox could not be read"
          description={q().error}
          actions={<Button label="Try again" onPress={() => triage.retry(triage.accountId())} />}
        />
      </If>
      <If when={q().state === "ready" && total() === 0}>
        <EmptyPane
          testID="triage-empty"
          title="Nothing waits here"
          description="Every conversation in this Inbox has a decision."
        />
      </If>
      <If when={q().state === "ready" && (q().reading ?? 0) > 0 && !q().classifierError}>
        <Text testID="triage-reading" class={cx(TEXT.caption, "px-6 pt-3")}>
          {`OpenAI is reading ${q().reading} conversation${q().reading === 1 ? "" : "s"}. Until it has, they wait in Needs you; piles fill in as it goes.`}
        </Text>
      </If>
      <If when={q().state === "ready" && !!q().classifierError}>
        <Text testID="triage-reading-error" class={cx(TYPE.sm, TEXT.danger, "px-6 pt-3")}>
          {`OpenAI could not read new mail: ${q().classifierError}. Suggestions come from your history until it can.`}
        </Text>
      </If>
      <If when={q().state === "ready" && triage.screening(triage.accountId()).length > 0}>
        <Screener accountId={triage.accountId()} waiting={triage.screening(triage.accountId())} />
      </If>
      <If when={q().state === "ready" && triage.screening(triage.accountId()).length === 0 && triage.piles(triage.accountId()).length > 0}>
        <Piles accountId={triage.accountId()} piles={triage.piles(triage.accountId())} />
      </If>
      <If when={q().state === "ready" && total() > 0 && triage.current() !== null && triage.screening(triage.accountId()).length === 0 && triage.piles(triage.accountId()).length === 0}>
        <View class={cx("px-6 pt-4 pb-3 gap-3 border-b", LINE.divider)}>
          <Header
            conversation={triage.current()!}
            position={`${total()} waiting${q().complete ? "" : " (newest 1,000 of this Inbox)"}`}
          />
          <If when={!!triage.current()!.exception || triage.current()!.watched === true}>
            <Text testID="triage-attention" class={cx(TYPE.sm, TEXT.danger)}>
              {triage.current()!.exception ?? "New mail in a conversation you watch"}
            </Text>
          </If>
          <Tldr conversation={triage.current()!} />
          <Earlier conversation={triage.current()!} />
          <Decisions conversation={triage.current()!} deadlines={q().deadlines} />
        </View>
        <HeldReader accountId={triage.accountId()} sourceId={triage.shown(triage.current()!)} />
      </If>
    </View>
  );
}

export function TriagePage() {
  void triage.start();
  const accounts = () => triageAccounts(app.accounts());
  return (
    <View testID="triage-page" class="flex-1 bg-background">
      <View class={cx("flex-row items-center gap-3 px-6 py-3 border-b", LINE.divider)}>
        <Tabs
          value={pretriage.view()}
          variant="segmented"
          size="small"
          accessibilityLabel="Triage views"
          onChange={(e) => pretriage.setView(e.value as TriageView)}
        >
          <Each of={VIEWS} key={(v: { value: TriageView; label: string }) => v.value}>
            {(v: () => { value: TriageView; label: string }) => (
              <Tab testID={`triage-view-${v().value}`} value={v().value} label={v().label} />
            )}
          </Each>
        </Tabs>
        <View class="flex-1" />
        <If when={pretriage.view() === "triage"}>
          <SegmentedControl
            label="Order"
            options={ORDERS}
            value={triage.order()}
            onChange={(order: Order) => triage.setOrder(order)}
          />
        </If>
        <Button testID="triage-undo" label="Undo" disabled={!triage.canUndo()} onPress={() => void triage.undo()} />
        <Button testID="triage-exit" variant="ghost" label="Exit" onPress={() => app.back()} />
      </View>
      <If
        when={accounts().length > 0}
        else={
          <EmptyPane
            testID="triage-no-mailbox"
            title="No Outlook mailbox"
            description="Triage works on Microsoft 365 mailboxes. Add one in Settings."
          />
        }
      >
        <If when={pretriage.view() === "triage" || pretriage.view() === "followups" || pretriage.view() === "commitments"}>
        <View class={cx("flex-row px-6 py-2 border-b", LINE.divider)}>
          <Tabs
            value={triage.accountId()}
            variant="segmented"
            size="small"
            accessibilityLabel="Mailboxes"
            onChange={(e) => triage.open(e.value)}
          >
            <Each of={accounts()} key={(a: AccountRef) => a.id}>
              {(a: () => AccountRef) => (
                <Tab
                  testID={`triage-tab-${mailboxLabel(a())}`}
                  value={a().id}
                  label={triage.queue(a().id).state === "ready" ? `${mailboxLabel(a())} ${triage.count(a().id)}` : mailboxLabel(a())}
                />
              )}
            </Each>
          </Tabs>
        </View>
        </If>
        <If when={pretriage.view() === "triage"}>
          <Body />
        </If>
        <If when={pretriage.view() === "settings"}>
          <RulesPane />
        </If>
        <If when={pretriage.view() === "digest"}>
          <Digest />
        </If>
        <If when={pretriage.view() === "orders"}>
          <Orders />
        </If>
        <If when={pretriage.view() === "followups"}>
          <FollowUpsView />
        </If>
        <If when={pretriage.view() === "commitments"}>
          <CommitmentsView />
        </If>
        <If when={pretriage.view() === "auto"}>
          <AutoTriaged />
        </If>
      </If>
    </View>
  );
}
