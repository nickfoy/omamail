// The Triage page's pre-triage views (docs/TRIAGE.md, "Automation and
// pre-triage", "Daily Digest", "Orders & Receipts", "Sent follow-ups"): the
// piles that come before Needs you, what was filed without you, the thresholds
// with what they would have done, the Digest, Orders & Receipts and Follow-ups.
import { effect, Scroll, signal, Text, View } from "nsh";
import { relativeTime } from "../../mail/listModel";
import { Button, confirmAction, cx, Input, LINE, ListSkeleton, Switch, TEXT, Textarea, TYPE } from "../../ui";
import { reader } from "../reader";
import {
  orderSections, pretriage, replayAt, STATUS_WORDS,
  type AutomationSetting, type DigestEntry, type DigestStory, type DigestTopic, type Filed, type OrderLine,
} from "./pretriage";
import { commitments, commitmentSections, type Commitment, type CommitmentDirection, type CommitmentSection } from "./commitments";
import { followUps, followUpSections, type FollowUpItem, type FollowUpKind } from "./followups";
import { byDomain, triage, type Conversation, type Deadline, type Pile } from "./store";

const NAMES: Record<string, string> = {
  done: "Done", noise: "Noise", digest: "Digest", know: "Know", order: "Orders", finance: "Finance", travel: "Travel",
  watch: "Watch", trip: "Trip over", reply: "Reply", act: "Act", bill: "Bill", invite: "Invitation",
  "followup-cleared": "Follow-up cleared",
};
const name = (decision: string) => NAMES[decision] ?? decision;
const percent = (value: number | null | undefined) => (value === null || value === undefined ? "" : `${Math.round(value * 100)}%`);

function who(from: { name?: string; email?: string } | undefined): string {
  return from?.name?.trim() || from?.email?.trim() || "Unknown sender";
}

function confirmLink(target: string): Promise<boolean> {
  return confirmAction({ title: "Open this link in your browser?", description: target, actionLabel: "Open link" });
}

// ------------------------------------------------------------------ piles

/** Why a conversation is in its pile, in a phrase: learning's evidence, or where it and OpenAI differ. */
function rowReason(c: Conversation): string {
  const s = c.suggestion;
  if (s?.by !== "openai") return s?.reason ?? "";
  const learned = c.learned?.decision;
  return learned && learned !== s.decision ? `OpenAI read it · your history says ${name(learned)}` : "OpenAI read it";
}

/** Confident suggestions, one row per decision, applied with one press each. */
export function Piles(props: { accountId: string; piles: Pile[] }) {
  const open = signal("");
  const total = () => props.piles.reduce((n, p) => n + p.conversations.length, 0);
  return (
    <Scroll testID="triage-piles" class="flex-1">
      <View class="px-6 py-4 gap-3">
        <View class="flex-row items-center gap-3">
          <Text class={cx(TEXT.title, "flex-1")}>{`Confirm piles (${total()})`}</Text>
          <Button testID="triage-piles-later" variant="ghost" label="One at a time instead" onPress={() => triage.pilesLater(props.accountId)} />
        </View>
        <Text class={TEXT.caption}>
          Triage is fairly sure about these. Accept all files a pile; Undo takes the whole pile back. Review a pile to take
          out what does not belong: it waits for you in Needs you.
        </Text>
        <Each of={props.piles} key={(p: Pile) => p.decision}>
          {(p: () => Pile) => (
            <View class={cx("border-b", LINE.divider)}>
              <View testID={`triage-pile-${p().decision}`} class="flex-row items-center gap-3 py-2">
                <Text class={cx(TEXT.body, "flex-1")}>{`${name(p().decision)} (${p().conversations.length})`}</Text>
                <Button
                  testID={`triage-pile-review-${p().decision}`}
                  variant="ghost"
                  label={open() === p().decision ? "Close" : "Review"}
                  onPress={() => open.set(open() === p().decision ? "" : p().decision)}
                />
                <Button
                  testID={`triage-pile-accept-${p().decision}`}
                  variant="primary"
                  label="Accept all"
                  onPress={() => triage.acceptPile(p().decision)}
                />
              </View>
              <If when={open() === p().decision}>
                <View class="pb-2 gap-2">
                  <Each of={byDomain(p().conversations)} key={(g: { domain: string; conversations: Conversation[] }) => g.domain}>
                    {(g: () => { domain: string; conversations: Conversation[] }) => (
                      <View testID={`triage-pile-domain-${g().domain}`} class="pl-4">
                        <View class={cx("flex-row items-center gap-3 py-1 border-b", LINE.divider)}>
                          <Text class={cx(TEXT.captionStrong, "flex-1")}>{`${g().domain} (${g().conversations.length})`}</Text>
                          <Button
                            testID={`triage-pile-domain-out-${g().domain}`}
                            size="small"
                            variant="ghost"
                            label="Not these"
                            onPress={() => triage.unpileSome(g().conversations)}
                          />
                          <Button
                            testID={`triage-pile-domain-accept-${g().domain}`}
                            size="small"
                            label={`Accept ${g().conversations.length}`}
                            onPress={() => triage.acceptSome(p().decision, g().conversations)}
                          />
                        </View>
                        <Each of={g().conversations} key={(c: Conversation) => c.threadId}>
                          {(c: () => Conversation) => (
                            <View testID={`triage-pile-row-${c().threadId}`} class="flex-row items-center gap-3 py-1 pl-4">
                              <View class="flex-1">
                                <Text class={TEXT.captionStrong}>{`${who(c().from)} · ${percent(c().suggestion?.confidence)}`}</Text>
                                <Text class={TEXT.body}>{c().subject || "(no subject)"}</Text>
                                <If when={rowReason(c()) !== ""}>
                                  <Text class={TEXT.caption}>{rowReason(c())}</Text>
                                </If>
                              </View>
                              <Button testID={`triage-pile-out-${c().threadId}`} size="small" variant="ghost" label="Not this" onPress={() => triage.unpile(c())} />
                              <Button testID={`triage-pile-one-${c().threadId}`} size="small" label={name(p().decision)} onPress={() => triage.acceptOne(c())} />
                            </View>
                          )}
                        </Each>
                      </View>
                    )}
                  </Each>
                </View>
              </If>
            </View>
          )}
        </Each>
      </View>
    </Scroll>
  );
}

// ------------------------------------------------------------------ auto-triaged

/** What the runner and sender rules filed in the last week, each with Undo. */
export function AutoTriaged() {
  const found = () => pretriage.filed();
  return (
    <Scroll testID="triage-auto" class="flex-1">
      <View class="px-6 py-4 gap-3">
        <View class="flex-row items-center gap-3">
          <Text class={cx(TEXT.title, "flex-1")}>Filed without you, last 7 days</Text>
          <Button variant="ghost" label="Refresh" onPress={() => pretriage.refreshFiled()} />
        </View>
        <Text class={TEXT.caption}>
          Filed by your sender rules and by decisions you set to automatic. Undo puts a conversation back in the Inbox
          and teaches Triage; too many undos pause that decision's automation.
        </Text>
        <If when={found().state === "loading" || found().state === "idle"}>
          <ListSkeleton testID="triage-auto-loading" />
        </If>
        <If when={found().state === "error"}>
          <Text class={TEXT.caption}>What was filed could not be read.</Text>
        </If>
        <If when={found().state === "ready" && found().list.length === 0}>
          <Text testID="triage-auto-empty" class={TEXT.body}>Nothing was filed without you this week.</Text>
        </If>
        <View>
          <Each of={found().list} key={(f: Filed) => `${f.accountId}\n${f.threadId}\n${f.decision}`}>
            {(f: () => Filed) => (
              <View testID={`triage-auto-${f().threadId}`} class={cx("flex-row items-center gap-3 py-2 border-b", LINE.divider)}>
                <View class="flex-1">
                  <Text class={TEXT.captionStrong}>
                    {[who(f().from), name(f().decision), f().source === "rule" ? "by rule" : f().source === "implicit" ? "you had replied" : percent(f().confidence),
                      relativeTime(new Date(f().decidedAt), new Date())].filter(Boolean).join(" · ")}
                  </Text>
                  <Text class={TEXT.body}>{f().subject || "(no subject)"}</Text>
                </View>
                <If when={!f().undone} else={<Text class={TEXT.caption}>Back in the Inbox</Text>}>
                  <Button testID={`triage-auto-undo-${f().threadId}`} size="small" variant="ghost" label="Undo" onPress={() => void pretriage.undoFiled(f())} />
                </If>
              </View>
            )}
          </Each>
        </View>
      </View>
    </Scroll>
  );
}

// ------------------------------------------------------------------ automation

const STEP = 0.01;
const round = (v: number) => Math.round(v * 100) / 100;

/** "would have filed 211 of 260 · 3 you'd have changed" for a threshold. */
export function consequence(s: AutomationSetting, at: number): string {
  if (!s.replay || s.replay.byConfidence.length === 0) return `learning (${Math.round(s.replay?.samples ?? 0)} examples so far)`;
  const [filed, wrong] = replayAt(s.replay, at);
  return `would have filed ${filed} of ${s.replay.total} · ${wrong} you'd have changed`;
}

function Threshold(props: { label: string; value: number; min: number; max: number; onChange: (v: number) => void; testID: string }) {
  return (
    <View class="flex-row items-center gap-1">
      <Text class={TEXT.caption}>{props.label}</Text>
      <Button testID={`${props.testID}-down`} size="small" variant="ghost" label="−" disabled={props.value <= props.min} onPress={() => props.onChange(round(Math.max(props.min, props.value - STEP)))} />
      <Text testID={props.testID} class={cx(TEXT.body, "w-10 text-center")}>{percent(props.value)}</Text>
      <Button testID={`${props.testID}-up`} size="small" variant="ghost" label="+" disabled={props.value >= props.max} onPress={() => props.onChange(round(Math.min(props.max, props.value + STEP)))} />
    </View>
  );
}

// ------------------------------------------------------------------ classifier

/** Whether OpenAI reads incoming mail: its key, kept in the system keyring, and how it is going. */
export function Classifier() {
  const status = () => pretriage.classifier();
  const key = signal("");
  const busy = signal(false);
  const problem = signal("");
  const save = async () => {
    if (key().trim() === "" || busy()) return;
    busy.set(true);
    problem.set("");
    const error = await pretriage.saveClassifierKey(key());
    busy.set(false);
    if (error) problem.set(error);
    else key.set("");
  };
  const remove = async () => {
    const sure = await confirmAction({
      title: "Stop reading mail with OpenAI?",
      description: "The key is removed from this computer's keyring. Suggestions come from your history alone.",
      actionLabel: "Remove key",
    });
    if (sure) await pretriage.clearClassifierKey();
  };
  return (
    <View testID="triage-classifier" class="gap-2">
      <Text class={TEXT.title}>Reading mail with OpenAI</Text>
      <Text class={TEXT.caption}>
        Each new conversation's sender, subject and first 2,000 characters go to OpenAI's Decisions API once, to
        suggest its decision and pile. Nothing is filed on OpenAI's word alone: automatic filing also needs your
        history to agree. About $0.0001 a conversation, billed to your OpenAI project.
      </Text>
      <If when={status().state === "ready" && status().configured}>
        <View class="flex-row items-center gap-3">
          <Text testID="triage-classifier-on" class={cx(TEXT.body, "flex-1")}>
            {`On · ${status().model} · ${status().classified} read since Omamail started`}
          </Text>
          <Button testID="triage-classifier-remove" variant="ghost" label="Remove key" onPress={() => void remove()} />
        </View>
        <If when={!!status().error}>
          <Text testID="triage-classifier-error" class={cx(TYPE.sm, TEXT.danger)}>{status().error ?? ""}</Text>
        </If>
        <ClassifierRules />
      </If>
      <If when={status().state === "ready" && !status().configured}>
        <View class="flex-row items-center gap-3">
          <View class="flex-1">
            <Input
              testID="triage-classifier-key"
              value={key()}
              masked
              invalid={problem() !== ""}
              disabled={busy()}
              placeholder="OpenAI API key (sk-…)"
              accessibilityLabel="OpenAI API key"
              onChange={(e) => key.set(e.value)}
              onSubmit={() => void save()}
            />
          </View>
          <Button
            testID="triage-classifier-save"
            variant="primary"
            label={busy() ? "Checking…" : "Check and save"}
            disabled={busy() || key().trim() === ""}
            onPress={() => void save()}
          />
        </View>
        <Text class={TEXT.caption}>The key is checked with one small request, then kept in this computer's keyring, never in a file.</Text>
        <If when={problem() !== ""}>
          <Text testID="triage-classifier-problem" class={cx(TYPE.sm, TEXT.danger)}>{problem()}</Text>
        </If>
      </If>
      <If when={status().state === "loading" || status().state === "idle"}>
        <ListSkeleton testID="triage-classifier-loading" />
      </If>
      <If when={status().state === "error"}>
        <Text class={TEXT.caption}>Whether OpenAI is set up could not be read.</Text>
      </If>
    </View>
  );
}

/** Your rules for OpenAI, in your own words, sent with every conversation it reads. */
function ClassifierRules() {
  const text = signal(pretriage.classifierRules());
  const saved = signal(pretriage.classifierRules());
  const busy = signal(false);
  const problem = signal("");
  const done = signal(false);
  const save = async () => {
    busy.set(true);
    problem.set("");
    done.set(false);
    const error = await pretriage.saveClassifierRules(text());
    busy.set(false);
    if (error) problem.set(error);
    else {
      saved.set(text().trim());
      done.set(true);
    }
  };
  return (
    <View testID="triage-classifier-rules" class="gap-2 pt-2">
      <Text class={TEXT.captionStrong}>Your rules for OpenAI</Text>
      <Text class={TEXT.caption}>
        Plain sentences, one per line. They go with every conversation, beside what you did with that sender before.
        Saving reads the Inbox again with them.
      </Text>
      <Textarea
        testID="triage-classifier-rules-text"
        value={text()}
        accessibilityLabel="Your rules for OpenAI"
        disabled={busy()}
        onChange={(e) => { text.set(e.value); done.set(false); }}
      />
      <View class="flex-row items-center gap-3">
        <Button
          testID="triage-classifier-rules-save"
          variant="primary"
          label={busy() ? "Saving…" : "Save rules"}
          disabled={busy() || text().trim() === "" || text().trim() === saved().trim()}
          onPress={() => void save()}
        />
        <If when={done()}>
          <Text class={TEXT.caption}>Saved. OpenAI is reading the Inbox again with them.</Text>
        </If>
      </View>
      <If when={problem() !== ""}>
        <Text testID="triage-classifier-rules-problem" class={cx(TYPE.sm, TEXT.danger)}>{problem()}</Text>
      </If>
    </View>
  );
}

/** Per decision: piles from, automatic above, and what each would have done. */
export function Automation() {
  const found = () => pretriage.automation();
  const save = (s: AutomationSetting, change: Partial<AutomationSetting>) => {
    const next = { ...s, ...change };
    void pretriage.setAutomation({ decision: next.decision, automatic: next.automatic, autoAt: next.autoAt, pileAt: Math.min(next.pileAt, next.autoAt) });
  };
  return (
    <View testID="triage-automation" class="gap-2">
      <Text class={TEXT.title}>Piles and automation</Text>
      <Text class={TEXT.caption}>
        {`A suggestion at least as sure as "Pile from" waits in its pile for Accept all. Turn Automatic on, and one at least as sure as "Automatic above" is filed without you and listed in Auto-triaged. The line under each says what that would have done over the last ${found().days} days, on mail the model had not learned from. Reply, Act and Bill always wait for you; clients, new senders and problems are never automated.`}
      </Text>
      <If when={found().state === "loading" || found().state === "idle"}>
        <ListSkeleton testID="triage-automation-loading" />
      </If>
      <If when={found().state === "error"}>
        <Text class={TEXT.caption}>The settings could not be read.</Text>
      </If>
      <Each of={found().list} key={(s: AutomationSetting) => s.decision}>
        {(s: () => AutomationSetting) => (
          <View testID={`triage-automation-${s().decision}`} class={cx("py-2 gap-1 border-b", LINE.divider)}>
            <View class="flex-row items-center gap-4">
              <Text class={cx(TEXT.body, "w-24")}>{name(s().decision)}</Text>
              <Threshold
                testID={`triage-pile-at-${s().decision}`}
                label="Pile from"
                value={s().pileAt}
                min={0.5}
                max={s().autoAt}
                onChange={(pileAt) => save(s(), { pileAt })}
              />
              <Threshold
                testID={`triage-auto-at-${s().decision}`}
                label="Automatic above"
                value={s().autoAt}
                min={0.8}
                max={0.99}
                onChange={(autoAt) => save(s(), { autoAt })}
              />
              <View class="flex-1" />
              <Switch
                testID={`triage-automatic-${s().decision}`}
                label="Automatic"
                checked={s().automatic}
                onChange={(e) => save(s(), { automatic: e.checked })}
              />
            </View>
            <Text class={TEXT.caption}>{`Automatic: ${consequence(s(), s().autoAt)} · Pile: ${consequence(s(), s().pileAt)}`}</Text>
            <If when={s().paused}>
              <Text class={cx(TYPE.sm, TEXT.danger)}>
                {`Paused: you took back ${s().week.undone} of ${s().week.filed} this week. Raise the threshold, or it resumes as undos age out.`}
              </Text>
            </If>
          </View>
        )}
      </Each>
    </View>
  );
}

// ------------------------------------------------------------------ digest

function Story(props: { digest: DigestEntry; topic: DigestTopic; story: DigestStory; item: number }) {
  const sources = () => props.story.from.map((n) => props.digest.body.sources[n]?.name).filter(Boolean).join(", ");
  const voted = (vote: string) => pretriage.voted(props.digest, props.item, vote);
  const vote = (v: "up" | "down" | "more") => void pretriage.vote(props.digest, props.item, v, props.topic.name);
  return (
    <View testID={`triage-story-${props.item}`} class={cx("py-2 gap-1 border-b", LINE.divider)}>
      <Text class={TEXT.captionStrong}>{props.story.title}</Text>
      <Text class={TEXT.body}>{props.story.summary}</Text>
      <View class="flex-row items-center gap-2">
        <Text class={cx(TEXT.caption, "flex-1")}>{`In ${sources()}`}</Text>
        <If when={props.story.links.length > 0}>
          <Button
            testID={`triage-story-more-${props.item}`}
            size="small"
            variant="ghost"
            label="Read more"
            onPress={() => {
              if (!voted("more")) vote("more");
              void reader.openLink(props.story.links[0], confirmLink);
            }}
          />
        </If>
        <Button testID={`triage-story-up-${props.item}`} size="small" variant={voted("up") ? "primary" : "ghost"} label="More like this" onPress={() => vote("up")} />
        <Button testID={`triage-story-down-${props.item}`} size="small" variant={voted("down") ? "primary" : "ghost"} label="Less" onPress={() => vote("down")} />
      </View>
    </View>
  );
}

/** Stories numbered across topics, the way votes are kept. */
function numbered(digest: DigestEntry): { topic: DigestTopic; stories: { story: DigestStory; item: number }[] }[] {
  let n = 0;
  return digest.body.topics.map((topic) => ({ topic, stories: topic.stories.map((story) => ({ story, item: n++ })) }));
}

export function Digest() {
  const found = () => pretriage.digests();
  const chosen = signal(0);
  const digest = () => found().list[chosen()] ?? null;
  effect(() => {
    const shown = digest();
    if (shown) pretriage.opened(shown);
  });
  const title = (d: DigestEntry) => {
    const when = new Date(d.builtAt);
    const day = when.toLocaleDateString(undefined, { weekday: "short", day: "numeric", month: "short" });
    const stories = d.body.topics.reduce((n, t) => n + t.stories.length, 0);
    return `Digest · ${day} · ${stories} stories from ${d.body.sources.length} newsletters, about ${d.body.minutes} min`;
  };
  return (
    <Scroll testID="triage-digest" class="flex-1">
      <View class="px-6 py-4 gap-3">
        <View class="flex-row items-center gap-3">
          <Text class={cx(TEXT.title, "flex-1")}>{digest() ? title(digest()!) : "Daily Digest"}</Text>
          <Button testID="triage-digest-older" variant="ghost" label="Older" disabled={chosen() >= found().list.length - 1} onPress={() => chosen.set(chosen() + 1)} />
          <Button testID="triage-digest-newer" variant="ghost" label="Newer" disabled={chosen() === 0} onPress={() => chosen.set(chosen() - 1)} />
          <Button testID="triage-digest-build" label={pretriage.building() ? "Building..." : "Build now"} disabled={pretriage.building()} onPress={() => void pretriage.buildNow()} />
        </View>
        <If when={found().state === "loading" || found().state === "idle"}>
          <ListSkeleton testID="triage-digest-loading" />
        </If>
        <If when={found().state === "error"}>
          <Text class={TEXT.caption}>The Digest could not be read.</Text>
        </If>
        <If when={found().state === "ready" && found().list.length === 0}>
          <Text testID="triage-digest-empty" class={TEXT.body}>
            No Digest yet. Newsletters you decide Digest are kept for it; it is built each day at 17:30, or now with Build now.
          </Text>
        </If>
        <If when={digest() !== null}>
          <Text class={TEXT.caption}>Summaries are written by Claude from the newsletters' text. Links are only those the newsletters held.</Text>
          <Each of={numbered(digest()!)} key={(g: { topic: DigestTopic; stories: { story: DigestStory; item: number }[] }) => g.topic.name}>
            {(g: () => { topic: DigestTopic; stories: { story: DigestStory; item: number }[] }) => (
              <View class="gap-1 pt-2">
                <Text class={TEXT.section}>{g().topic.name}</Text>
                <Each of={g().stories} key={(s: { story: DigestStory; item: number }) => String(s.item)}>
                  {(s: () => { story: DigestStory; item: number }) => (
                    <Story digest={digest()!} topic={g().topic} story={s().story} item={s().item} />
                  )}
                </Each>
              </View>
            )}
          </Each>
        </If>
      </View>
    </Scroll>
  );
}

// ------------------------------------------------------------------ orders

function orderLine(o: OrderLine): string {
  const status = STATUS_WORDS[o.status] ?? o.status;
  const due = o.expected && ["ordered", "shipped"].includes(o.status) ? ` · due ${o.expected}` : "";
  const parcel = [o.carrier, o.tracking].filter(Boolean).join(" ");
  return [status + due, parcel, o.amount].filter(Boolean).join(" · ");
}

export function Orders() {
  const found = () => pretriage.orders();
  return (
    <Scroll testID="triage-orders" class="flex-1">
      <View class="px-6 py-4 gap-3">
        <View class="flex-row items-center gap-3">
          <Text class={cx(TEXT.title, "flex-1")}>Orders & Receipts</Text>
          <Button variant="ghost" label="Refresh" onPress={() => pretriage.refreshOrders()} />
        </View>
        <Text class={TEXT.caption}>Mail you decide Orders is grouped here by order and archived; its latest message says where it is.</Text>
        <If when={found().state === "loading" || found().state === "idle"}>
          <ListSkeleton testID="triage-orders-loading" />
        </If>
        <If when={found().state === "error"}>
          <Text class={TEXT.caption}>The orders could not be read.</Text>
        </If>
        <If when={found().state === "ready" && found().list.length === 0}>
          <Text testID="triage-orders-empty" class={TEXT.body}>No orders yet. Decide Orders on a receipt or shipping notice and it appears here.</Text>
        </If>
        <Each of={orderSections(found().list, new Date())} key={(s: { title: string; orders: OrderLine[] }) => s.title}>
          {(s: () => { title: string; orders: OrderLine[] }) => (
            <View class="gap-1 pt-2">
              <Text class={TEXT.section}>{s().title}</Text>
              <Each of={s().orders} key={(o: OrderLine) => `${o.accountId}\n${o.messageIds[0]}`}>
                {(o: () => OrderLine) => (
                  <View testID={`triage-order-${o().messageIds[0]}`} class={cx("flex-row items-center gap-3 py-2 border-b", LINE.divider)}>
                    <View class="flex-1">
                      <Text class={TEXT.captionStrong}>{[o().merchant || "Unknown shop", o().orderNo].filter(Boolean).join(" · ")}</Text>
                      <Text class={o().status === "problem" ? cx(TYPE.sm, TEXT.danger) : TEXT.body}>{orderLine(o())}</Text>
                      <Text class={TEXT.caption}>{o().subject}</Text>
                    </View>
                    <Switch
                      testID={`triage-order-business-${o().messageIds[0]}`}
                      label="Business"
                      checked={o().business === true}
                      onChange={(e) => void pretriage.setBusiness(o(), e.checked)}
                    />
                  </View>
                )}
              </Each>
            </View>
          )}
        </Each>
      </View>
    </Scroll>
  );
}

// ------------------------------------------------------------------ follow-ups

const DAYS = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
const KIND_WORDS: Record<FollowUpKind, string> = { waiting: "Waiting on them", owe: "You owe them" };

function day(iso: string | null): string {
  if (!iso) return "";
  const d = new Date(iso);
  return Number.isNaN(d.getTime()) ? "" : `${DAYS[d.getDay()]} ${d.getDate()}`;
}

function deadlineLabel(d: Deadline): string {
  const [y, m, dd] = d.date.split("-").map(Number);
  const at = new Date(y, (m ?? 1) - 1, dd ?? 1);
  return `${d.label} · ${DAYS[at.getDay()]} ${at.getDate()}`;
}

function recipients(item: FollowUpItem): string {
  const to = item.to.filter(Boolean);
  if (to.length === 0) return "No recipient";
  return to.length > 2 ? `${to.slice(0, 2).join(", ")} +${to.length - 2}` : to.join(", ");
}

/** The deadline chips a follow-up is set or extended with. */
function DuePicker(props: { id: string; deadlines: Deadline[]; prompt: string; onPick: (due: string) => void; onCancel: () => void }) {
  return (
    <View testID={`triage-followup-due-${props.id}`} class="flex-row flex-wrap items-center gap-2 pt-2">
      <Text class={TEXT.caption}>{props.prompt}</Text>
      <Each of={props.deadlines} key={(d: Deadline) => d.id}>
        {(d: () => Deadline) => (
          <Button testID={`triage-followup-due-${props.id}-${d().id}`} size="small" label={deadlineLabel(d())} onPress={() => props.onPick(d().due)} />
        )}
      </Each>
      <Button size="small" variant="ghost" label="Cancel" onPress={() => props.onCancel()} />
    </View>
  );
}

/** An open follow-up: the chaser (or the reply you owe) is the main action; Extend and Done beside it. */
function OpenFollowUp(props: { accountId: string; item: FollowUpItem; deadlines: Deadline[]; overdue: boolean }) {
  const extending = signal(false);
  const item = () => props.item;
  return (
    <View testID={`triage-followup-${item().id}`} class={cx("py-2 border-b", LINE.divider)}>
      <View class="flex-row items-center gap-3">
        <View class="flex-1">
          <Text class={TEXT.captionStrong}>{recipients(item())}</Text>
          <Text class={TEXT.body}>{item().subject}</Text>
          <Text class={props.overdue ? cx(TYPE.sm, TEXT.danger) : TEXT.caption}>
            {[item().kind ? KIND_WORDS[item().kind!] : "", item().due ? `due ${day(item().due)}` : "", item().sentAt ? `sent ${day(item().sentAt)}` : ""]
              .filter(Boolean).join(" · ")}
          </Text>
        </View>
        <Button
          testID={`triage-followup-nudge-${item().id}`}
          variant={props.overdue ? "primary" : "default"}
          label={item().kind === "owe" ? "Reply..." : "Nudge..."}
          onPress={() => followUps.nudge(props.accountId, item())}
        />
        <Button testID={`triage-followup-extend-${item().id}`} label="Extend..." onPress={() => extending.set(!extending())} />
        <Button testID={`triage-followup-done-${item().id}`} label="Done" onPress={() => void followUps.set(props.accountId, item(), "done")} />
      </View>
      <If when={extending()}>
        <DuePicker
          id={item().id}
          deadlines={props.deadlines}
          prompt="Follow up by"
          onPick={(due) => {
            extending.set(false);
            void followUps.set(props.accountId, item(), item().kind ?? "waiting", due);
          }}
          onCancel={() => extending.set(false)}
        />
      </If>
    </View>
  );
}

/** A send with no follow-up: Waiting on them or You owe them (with a date), or none. */
function UnsetFollowUp(props: { accountId: string; item: FollowUpItem; deadlines: Deadline[] }) {
  const picking = signal<FollowUpKind | null>(null);
  const item = () => props.item;
  const suggested = () => item().suggestion ?? null;
  // A promise with no date is followed up at the end of this week.
  const suggestedDue = () => suggested()?.due ?? props.deadlines.find((d) => d.id === "thisWeek")?.due ?? null;
  return (
    <View testID={`triage-sent-${item().id}`} class={cx("py-2 border-b", LINE.divider)}>
      <View class="flex-row items-center gap-3">
        <View class="flex-1">
          <Text class={TEXT.captionStrong}>{recipients(item())}</Text>
          <Text class={TEXT.body}>{item().subject}</Text>
          <Text class={TEXT.caption}>
            {[item().sentAt ? `sent ${day(item().sentAt)}` : "", suggested() ? `You wrote: ${suggested()!.what}` : ""].filter(Boolean).join(" · ")}
          </Text>
        </View>
        <If when={suggested() !== null && suggestedDue() !== null}>
          <Button
            testID={`triage-sent-suggested-${item().id}`}
            variant="primary"
            label={`${KIND_WORDS[suggested()!.kind]} · ${day(suggestedDue())}`}
            onPress={() => void followUps.set(props.accountId, item(), suggested()!.kind, suggestedDue()!)}
          />
        </If>
        <Button testID={`triage-sent-waiting-${item().id}`} label="Waiting on them..." onPress={() => picking.set("waiting")} />
        <Button testID={`triage-sent-owe-${item().id}`} label="I owe them..." onPress={() => picking.set("owe")} />
        <Button testID={`triage-sent-none-${item().id}`} variant="ghost" label="No follow-up" onPress={() => void followUps.set(props.accountId, item(), "none")} />
      </View>
      <If when={picking() !== null}>
        <DuePicker
          id={item().id}
          deadlines={props.deadlines}
          prompt={picking() === "owe" ? "I owe them by" : "Follow up by"}
          onPick={(due) => {
            const kind = picking()!;
            picking.set(null);
            void followUps.set(props.accountId, item(), kind, due);
          }}
          onCancel={() => picking.set(null)}
        />
      </If>
    </View>
  );
}

export function FollowUpsView() {
  const accountId = () => triage.accountId();
  const found = () => followUps.of(accountId());
  const sections = () => followUpSections(found().open, new Date());
  return (
    <Scroll testID="triage-followups" class="flex-1">
      <View class="px-6 py-4 gap-3">
        <View class="flex-row items-center gap-3">
          <Text class={cx(TEXT.title, "flex-1")}>Follow-ups</Text>
          <Button variant="ghost" label="Refresh" onPress={() => followUps.refresh(accountId())} />
        </View>
        <Text class={TEXT.caption}>
          Every send gets a follow-up. Waiting on them clears when they reply; I owe them clears when you write again.
          Nudge and Reply open the composer: you write it and press Send.
        </Text>
        <If when={found().state === "loading" && found().open.length + found().unset.length === 0}>
          <ListSkeleton testID="triage-followups-loading" />
        </If>
        <If when={found().state === "error"}>
          <Text testID="triage-followups-error" class={TEXT.caption}>Sent mail could not be read from Outlook. Refresh to try again.</Text>
        </If>
        <If when={found().state === "ready" && found().open.length + found().unset.length === 0}>
          <Text testID="triage-followups-empty" class={TEXT.body}>Nothing to follow up. Sends from the last week all have a follow-up, or need none.</Text>
        </If>
        <Each of={sections()} key={(s: { title: string; items: FollowUpItem[] }) => s.title}>
          {(s: () => { title: string; items: FollowUpItem[] }) => (
            <View class="gap-1 pt-2">
              <Text class={TEXT.section}>{`${s().title} (${s().items.length})`}</Text>
              <Each of={s().items} key={(f: FollowUpItem) => f.id}>
                {(f: () => FollowUpItem) => (
                  <OpenFollowUp accountId={accountId()} item={f()} deadlines={found().deadlines} overdue={s().title === "Overdue"} />
                )}
              </Each>
            </View>
          )}
        </Each>
        <If when={found().unset.length > 0}>
          <View class="gap-1 pt-4">
            <Text class={TEXT.section}>{`Sent without a follow-up (${found().unset.length})`}</Text>
            <Each of={found().unset} key={(f: FollowUpItem) => f.id}>
              {(f: () => FollowUpItem) => <UnsetFollowUp accountId={accountId()} item={f()} deadlines={found().deadlines} />}
            </Each>
          </View>
        </If>
        <If when={found().cleared.length > 0}>
          <View testID="triage-followups-cleared" class="gap-1 pt-4">
            <Text class={TEXT.section}>Cleared just now</Text>
            <Each of={found().cleared} key={(f: FollowUpItem) => f.id}>
              {(f: () => FollowUpItem) => <Text class={TEXT.caption}>{`${f().reason ?? "Answered"}: ${f().subject}`}</Text>}
            </Each>
            <Text class={TEXT.caption}>Undo is in Auto-triaged.</Text>
          </View>
        </If>
      </View>
    </Scroll>
  );
}

const DIRECTION_WORDS: Record<CommitmentDirection, string> = { owe: "You owe", waiting: "They owe you" };

/** One promise: who, what, when, and the mail it came from, so a misreading shows. */
function OpenCommitment(props: { accountId: string; item: Commitment; deadlines: Deadline[]; overdue: boolean }) {
  const extending = signal(false);
  const item = () => props.item;
  const when = () =>
    [
      item().due ? `due ${day(item().due)}` : "no date given",
      item().subject ? `from "${item().subject}"` : "",
      item().sourceDate ? day(item().sourceDate) : "",
    ].filter(Boolean).join(" · ");
  return (
    <View testID={`triage-commitment-${item().id}`} class={cx("py-2 border-b", LINE.divider)}>
      <View class="flex-row items-center gap-3">
        <View class="flex-1">
          <Text class={TEXT.captionStrong}>{`${DIRECTION_WORDS[item().direction]} · ${item().who || "someone"}`}</Text>
          <Text class={TEXT.body}>{item().what}</Text>
          <Text class={props.overdue ? cx(TYPE.sm, TEXT.danger) : TEXT.caption}>{when()}</Text>
          <If when={item().answered}>
            <Text testID={`triage-commitment-answered-${item().id}`} class={TEXT.caption}>
              {item().direction === "owe" ? "You wrote on this conversation since. Done?" : "They wrote back since. Done?"}
            </Text>
          </If>
        </View>
        <Button
          testID={`triage-commitment-reply-${item().id}`}
          variant={props.overdue && !item().answered ? "primary" : "default"}
          label={item().direction === "owe" ? "Reply..." : "Nudge..."}
          onPress={() => commitments.reply(props.accountId, item())}
        />
        <Button testID={`triage-commitment-extend-${item().id}`} label="Extend..." onPress={() => extending.set(!extending())} />
        <Button
          testID={`triage-commitment-done-${item().id}`}
          variant={item().answered ? "primary" : "default"}
          label="Done"
          onPress={() => void commitments.set(props.accountId, item(), { status: "done" })}
        />
        <Button
          testID={`triage-commitment-drop-${item().id}`}
          variant="ghost"
          label="Not a promise"
          onPress={() => void commitments.set(props.accountId, item(), { status: "dropped" })}
        />
      </View>
      <If when={extending()}>
        <DuePicker
          id={`c${item().id}`}
          deadlines={props.deadlines}
          prompt="Due by"
          onPick={(due) => {
            extending.set(false);
            void commitments.set(props.accountId, item(), { due });
          }}
          onCancel={() => extending.set(false)}
        />
      </If>
    </View>
  );
}

function CommitmentGroup(props: { accountId: string; title: string; testID: string; sections: CommitmentSection[]; deadlines: Deadline[]; empty: string }) {
  return (
    <View testID={props.testID} class="gap-1 pt-2">
      <Text class={TEXT.title}>{props.title}</Text>
      <If when={props.sections.length === 0}>
        <Text class={TEXT.caption}>{props.empty}</Text>
      </If>
      <Each of={props.sections} key={(s: CommitmentSection) => s.title}>
        {(s: () => CommitmentSection) => (
          <View class="gap-1 pt-2">
            <Text class={TEXT.section}>{`${s().title} (${s().items.length})`}</Text>
            <Each of={s().items} key={(c: Commitment) => String(c.id)}>
              {(c: () => Commitment) => (
                <OpenCommitment accountId={props.accountId} item={c()} deadlines={props.deadlines} overdue={s().title === "Overdue"} />
              )}
            </Each>
          </View>
        )}
      </Each>
    </View>
  );
}

export function CommitmentsView() {
  const accountId = () => triage.accountId();
  const found = () => commitments.of(accountId());
  const now = () => new Date();
  return (
    <Scroll testID="triage-commitments" class="flex-1">
      <View class="px-6 py-4 gap-3">
        <View class="flex-row items-center gap-3">
          <Text class={cx(TEXT.title, "flex-1")}>Commitments</Text>
          <Button variant="ghost" label="Refresh" onPress={() => commitments.refresh(accountId())} />
        </View>
        <Text class={TEXT.caption}>
          Promises OpenAI read in your sent mail and in people's mail from the last two weeks: what you owe, and what you are
          owed. Nothing here changes Outlook. Reply and Nudge open the composer.
        </Text>
        <If when={!found().reading.configured}>
          <Text testID="triage-commitments-no-key" class={TEXT.body}>Add an OpenAI key in Rules & automation to read promises from your mail.</Text>
        </If>
        <If when={found().reading.pending > 0}>
          <Text testID="triage-commitments-reading" class={TEXT.caption}>
            {`Reading ${found().reading.pending === 1 ? "1 more message" : `${found().reading.pending}+ more messages`} for promises. Refresh in a minute.`}
          </Text>
        </If>
        <If when={found().reading.error}>
          <Text testID="triage-commitments-reading-error" class={cx(TYPE.sm, TEXT.danger)}>{`Last read failed: ${found().reading.error}`}</Text>
        </If>
        <If when={found().state === "loading" && found().open.length === 0}>
          <ListSkeleton testID="triage-commitments-loading" />
        </If>
        <If when={found().state === "error"}>
          <Text testID="triage-commitments-error" class={TEXT.caption}>The ledger could not be read. Refresh to try again.</Text>
        </If>
        <If when={found().state === "ready"}>
          <CommitmentGroup
            accountId={accountId()}
            testID="triage-commitments-owe"
            title="I owe"
            sections={commitmentSections(found().open, "owe", now())}
            deadlines={found().deadlines}
            empty="Nothing you promised is open."
          />
          <CommitmentGroup
            accountId={accountId()}
            testID="triage-commitments-waiting"
            title="Waiting on them"
            sections={commitmentSections(found().open, "waiting", now())}
            deadlines={found().deadlines}
            empty="Nobody owes you anything right now."
          />
          <If when={found().done.length > 0}>
            <View testID="triage-commitments-done" class="gap-1 pt-4">
              <Text class={TEXT.section}>{`Done this week (${found().done.length})`}</Text>
              <Each of={found().done} key={(c: Commitment) => String(c.id)}>
                {(c: () => Commitment) => (
                  <View class="flex-row items-center gap-3">
                    <Text class={cx(TEXT.caption, "flex-1")}>{`${DIRECTION_WORDS[c().direction]} · ${c().who}: ${c().what}`}</Text>
                    <Button
                      testID={`triage-commitment-reopen-${c().id}`}
                      size="small"
                      variant="ghost"
                      label="Reopen"
                      onPress={() => void commitments.set(accountId(), c(), { status: "open" })}
                    />
                  </View>
                )}
              </Each>
            </View>
          </If>
        </If>
      </View>
    </Scroll>
  );
}
