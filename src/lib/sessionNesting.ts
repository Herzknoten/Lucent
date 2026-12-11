// Sessions started by another session (Richard, 2026-12-10: « it doesnt seem to recognize sessions nested within a
// session … » and « nested session maybe see what can we do to show differently »). The status feeds give each
// session its Remote Control id (`bridge`) and, for a child, its parent's id (`parent`, from the send_message
// wrapper) or title (`parentTitle`, from « via the "X" session »). Children nest under a live parent; a child whose
// parent is gone stays at the top level.

import type { ClaudeSession } from "../types/lucent";

export type SessionNode = { session: ClaudeSession; children: ClaudeSession[] };

const RANK: Record<ClaudeSession["state"], number> = { waiting: 0, working: 1, done: 2, idle: 3 };
/** A finished child leaves the bar after this long (it stays in the list). */
export const CHILD_DONE_ON_BAR_S = 10 * 60;

const norm = (t: string) => t.trim().toLowerCase();

export function parentOf(child: ClaudeSession, all: ClaudeSession[]): ClaudeSession | null {
  if (child.parent) {
    const hit = all.find((p) => p !== child && (p.bridge === child.parent || p.id === child.parent));
    if (hit) return hit;
  }
  if (child.parentTitle) {
    const want = norm(child.parentTitle);
    const hit = all.find((p) => p !== child && norm(p.title) === want);
    if (hit) return hit;
  }
  return null;
}

/** Top-level sessions with their children, in the feed's order (one level: a grandchild joins its top ancestor). */
export function nest(all: ClaudeSession[]): SessionNode[] {
  const top = (s: ClaudeSession): ClaudeSession => {
    let at = s;
    for (let i = 0; i < 5; i++) {
      const p = parentOf(at, all);
      if (!p || p === s) break;
      at = p;
    }
    return at;
  };
  const nodes = new Map<string, SessionNode>();
  for (const s of all) {
    const root = top(s);
    if (root === s) {
      if (!nodes.has(s.id)) nodes.set(s.id, { session: s, children: [] });
    } else {
      const node = nodes.get(root.id) ?? { session: root, children: [] };
      node.children.push(s);
      nodes.set(root.id, node);
    }
  }
  const order = new Map(all.map((s, i) => [s.id, i]));
  return [...nodes.values()].sort((a, b) => (order.get(a.session.id) ?? 0) - (order.get(b.session.id) ?? 0));
}

/** The most urgent state among a session and its children: a blocked child never hides behind an idle parent. */
export function groupState(node: SessionNode): ClaudeSession["state"] {
  return [node.session, ...node.children].reduce((best, s) => (RANK[s.state] < RANK[best] ? s.state : best), node.session.state);
}

/** Children worth a satellite dot on the bar: busy, waiting, or finished within the last 10 minutes. */
export function barChildren(node: SessionNode): ClaudeSession[] {
  return node.children.filter((c) => c.state === "waiting" || c.state === "working" || (c.state === "done" && c.idleS <= CHILD_DONE_ON_BAR_S));
}

export function childSummary(children: ClaudeSession[]): string {
  const waiting = children.filter((c) => c.state === "waiting").length;
  const working = children.filter((c) => c.state === "working").length;
  const parts = [`${children.length} session${children.length === 1 ? "" : "s"}`];
  if (waiting) parts.push(`${waiting} needs you`);
  if (working) parts.push(`${working} working`);
  return parts.join(" · ");
}
