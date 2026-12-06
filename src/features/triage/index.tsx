// Feature entry: the shell imports only what this file exports.
//
// Triage (docs/TRIAGE.md, "The Triage screen"): a page over the mail that
// works through each mailbox's Inbox one conversation at a time. Commands
// are buttons. Act's deadlines replace the decision row instead of popping
// up, and every step can be taken back with Undo.
import { signal, Text, View } from "nsh";
import { app, type AccountRef } from "../../app/store";
import { relativeTime } from "../../mail/listModel";
import {
  Button, cx, EmptyPane, LINE, ListSkeleton, SegmentedControl, Tab, Tabs, TEXT,
} from "../../ui";
import { HeldReader } from "../reader";
import { mailboxLabel, triage, triageAccounts, type Conversation, type Deadline, type Order } from "./store";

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

function Decisions(props: { deadlines: Deadline[] }) {
  // Act asks for its deadline in the same place: the row is replaced, never covered.
  const choosing = signal(false);
  const act = (due: string) => {
    choosing.set(false);
    triage.decide("act", due);
  };
  return (
    <If
      when={choosing()}
      else={
        <View testID="triage-decisions" class="flex-row flex-wrap items-center gap-2">
          <Button testID="triage-noise" label="Noise" onPress={() => triage.decide("noise")} />
          <Button testID="triage-digest" label="Digest" onPress={() => triage.decide("digest")} />
          <Button testID="triage-know" label="Know" onPress={() => triage.decide("know")} />
          <Button testID="triage-act" variant="primary" label="Act..." onPress={() => choosing.set(true)} />
          <Button testID="triage-watch" label="Watch" onPress={() => triage.decide("watch")} />
          <Button testID="triage-travel" label="Travel" onPress={() => triage.decide("travel")} />
          <Button testID="triage-order" label="Orders" onPress={() => triage.decide("order")} />
          <Button testID="triage-skip" variant="ghost" label="Skip" onPress={() => triage.skip()} />
        </View>
      }
    >
      <View testID="triage-deadlines" class="flex-row flex-wrap items-center gap-2">
        <Text class={TEXT.caption}>Act by</Text>
        <Each of={props.deadlines} key={(d: Deadline) => d.id}>
          {(d: () => Deadline) => (
            <Button
              testID={`triage-due-${d().id}`}
              label={`${d().label} · ${deadlineDay(d())}`}
              onPress={() => act(d().due)}
            />
          )}
        </Each>
        <Button testID="triage-act-cancel" variant="ghost" label="Cancel" onPress={() => choosing.set(false)} />
      </View>
    </If>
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
          <Decisions deadlines={q().deadlines} />
        </View>
        <HeldReader accountId={triage.accountId()} sourceId={triage.current()!.latestId} />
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
