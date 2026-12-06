// Feature entry: the shell imports only what this file exports.
//
// Triage (docs/TRIAGE.md, "The Triage screen"): a page over the mail that
// works through each mailbox's Inbox one conversation at a time. Commands
// are buttons. Act's deadlines replace the decision row instead of popping
// up, and every step can be taken back with Undo.
import { Scroll, signal, Text, View } from "nsh";
import { app, type AccountRef } from "../../app/store";
import { relativeTime } from "../../mail/listModel";
import {
  Button, cx, EmptyPane, LINE, ListSkeleton, ReaderSkeleton, scaled, SegmentedControl, Tab, Tabs, TEXT, TextView, TYPE,
} from "../../ui";
import * as Html from "../../mail/message/html";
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

// The message text, in the reader's reading mode: 15 on 24, at a readable measure.
const BODY_CLASSES = {
  root: "font-sans text-foreground gap-4",
  paragraph: "text-foreground",
  heading: "text-bright font-semibold",
  link: "text-primary underline",
  blockquote: "border-l-2 border-border pl-3 text-text-secondary",
  code: "font-mono bg-muted",
  codeBlock: "font-mono bg-muted rounded-(--radius) p-3",
  rule: "bg-border",
  tableGrid: "border-0",
  tableRow: "border-0 border-t border-border first:border-t-0",
  tableCell: "border-0 px-2 py-1",
  tableHeaderCell: "border-0 px-2 py-1 font-semibold bg-muted",
  listMarker: "text-text-secondary",
};

function MessageText(props: { conversation: Conversation }) {
  const body = () => triage.body(props.conversation);
  const plain = () => Html.plainDocument(Html.readableText(body().text), body().fromHtml);
  const size = () => scaled(15);
  const styles = () => {
    const s = size();
    const line = Math.round(s * 1.6);
    const h = (k: number) => ({ fontSize: Math.round(s * k), lineHeight: Math.round(s * k * 1.3) });
    return {
      root: { fontSize: s, lineHeight: line },
      paragraph: { fontSize: s, lineHeight: line },
      listItem: { fontSize: s, lineHeight: line },
      tableCell: { fontSize: s },
      tableHeaderCell: { fontSize: s },
      heading1: h(1.6), heading2: h(1.35), heading3: h(1.2), heading4: h(1.1), heading5: h(1), heading6: h(1),
    };
  };
  return (
    <View testID="triage-body" class="max-w-[720px]">
      <If when={body().state === "loading"}>
        <ReaderSkeleton testID="triage-body-loading" />
      </If>
      <If when={body().state === "error"}>
        <View class="gap-2">
          <Text class={cx(TYPE.message, "text-foreground")}>{props.conversation.snippet}</Text>
          <View class="flex-row items-center gap-3">
            <Text class={TEXT.caption}>The full message could not be opened.</Text>
            <Button size="small" label="Try again" onPress={() => triage.retryBody(props.conversation)} />
          </View>
        </View>
      </If>
      <If when={body().state === "ready"}>
        <TextView
          testID="triage-body-text"
          html={body().html || undefined}
          document={body().html ? undefined : plain()}
          selectable
          links="report"
          classes={BODY_CLASSES}
          styles={styles()}
          renderImage={() => null}
        />
      </If>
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
          <Button testID="triage-act" variant="primary" label="Act..." onPress={() => choosing.set(true)} />
          <Button testID="triage-watch" label="Watch" onPress={() => triage.decide("watch")} />
          <Button testID="triage-travel" label="Travel" onPress={() => triage.decide("travel")} />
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
        <Scroll class="flex-1" contentClass="px-6 py-5">
          <MessageText conversation={triage.current()!} />
        </Scroll>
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
