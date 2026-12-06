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
  Button, cx, EmptyPane, LINE, ListRow, ListSkeleton, SegmentedControl, Tab, Tabs, TEXT, TextEditor,
} from "../../ui";
import { inlineReplyAddresses, type InlineReplyMode } from "../compose/store";
import { HeldReader, reader } from "../reader";
import {
  mailboxLabel, triage, triageAccounts, type Conversation, type Deadline, type FollowUp, type Order, type ThreadMessage,
} from "./store";

export { triage } from "./store";

const ORDERS = [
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

function Header(props: { conversation: Conversation; position: string }) {
  const c = () => props.conversation;
  const when = () => relativeTime(new Date(c().date), new Date());
  return (
    <View testID="triage-item" class="gap-1">
      <View class="flex-row items-center gap-3">
        <Text class={cx(TEXT.captionStrong, "flex-1")}>{sender(c())}</Text>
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

function ReplyRow(props: { conversation: Conversation; deadlines: Deadline[]; onClose: () => void }) {
  const mode = signal<InlineReplyMode>("reply");
  const picking = signal(false);
  const sending = signal(false);
  const chosen = signal<FollowUp | null>(defaultFollowUp(props.deadlines));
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
      <If when={picking()}>
        <View testID="triage-follow-ups" class="flex-row flex-wrap items-center gap-2">
          <SegmentedControl
            label="Follow-up"
            options={FOLLOW_KINDS}
            value={chosen()?.kind ?? "waiting"}
            onChange={(kind: FollowUp["kind"]) => chosen.set({ kind, due: chosen()?.due ?? defaultFollowUp(props.deadlines)?.due ?? "" })}
          />
          <Each of={props.deadlines.filter((d) => d.id !== "today")} key={(d: Deadline) => d.id}>
            {(d: () => Deadline) => (
              <Button
                testID={`triage-follow-${d().id}`}
                label={`${d().label} · ${deadlineDay(d())}`}
                onPress={() => {
                  chosen.set({ kind: chosen()?.kind ?? "waiting", due: d().due });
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

function Decisions(props: { conversation: Conversation; deadlines: Deadline[] }) {
  // Act and Reply ask for more in the same place: the row is replaced, never covered.
  const row = signal<"decide" | "act" | "bill" | "reply">("decide");
  effect(() => {
    props.conversation.threadId;
    untracked(() => row.set("decide"));
  });
  const act = (due: string) => {
    const decision = row() === "bill" ? "bill" : "act";
    row.set("decide");
    triage.decide(decision, due);
  };
  return (
    <View>
      <If when={row() === "decide"}>
        <View testID="triage-decisions" class="flex-row flex-wrap items-center gap-2">
          <Button
            testID="triage-reply-open"
            variant="primary"
            label="Reply..."
            onPress={() => {
              // A reply answers the newest message, so that is the one shown.
              triage.show(props.conversation, props.conversation.latestId);
              row.set("reply");
            }}
          />
          <Button testID="triage-act" label="Act..." onPress={() => row.set("act")} />
          <Button testID="triage-noise" label="Noise" onPress={() => triage.decide("noise")} />
          <Button testID="triage-digest" label="Digest" onPress={() => triage.decide("digest")} />
          <Button testID="triage-know" label="Know" onPress={() => triage.decide("know")} />
          <Button testID="triage-watch" label="Watch" onPress={() => triage.decide("watch")} />
          <Button testID="triage-travel" label="Travel" onPress={() => triage.decide("travel")} />
          <Button testID="triage-order" label="Orders" onPress={() => triage.decide("order")} />
          <Button testID="triage-finance" label="Finance" onPress={() => triage.decide("finance")} />
          <Button testID="triage-bill" label="Bill..." onPress={() => row.set("bill")} />
          <Button testID="triage-skip" variant="ghost" label="Skip" onPress={() => triage.skip()} />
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

function Body() {
  const q = () => triage.queue(triage.accountId());
  const total = () => q().conversations.length;
  return (
    <View class="flex-1">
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
      <If when={q().state === "ready" && total() > 0 && triage.current() !== null}>
        <View class={cx("px-6 pt-4 pb-3 gap-3 border-b", LINE.divider)}>
          <Header
            conversation={triage.current()!}
            position={`${total()} waiting${q().complete ? "" : " (newest 1,000 of this Inbox)"}`}
          />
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
        <Text class={cx(TEXT.title, "flex-1")}>Triage</Text>
        <SegmentedControl
          label="Order"
          options={ORDERS}
          value={triage.order()}
          onChange={(order: Order) => triage.setOrder(order)}
        />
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
        <Body />
      </If>
    </View>
  );
}
