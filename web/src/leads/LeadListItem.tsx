import { Link } from "react-router-dom";
import type { LeadItem } from "../api/types/LeadItem";
import { Tag } from "../components/Tag";
import { TimeAgo } from "../components/TimeAgo";
import { sourceLabel, statusLabel } from "./labels";

/** One lead in the inbox: a card that is the way to the lead's page, saying
 * who they are, how to reach them, how long since they came, and where they
 * are, with where they came from as tags. */
export function LeadListItem({ lead }: { lead: LeadItem }) {
  return (
    <li>
      <Link
        to={`/leads/${lead.id}`}
        className="flex flex-col gap-2 rounded-md border border-neutral-200 p-3"
      >
        <div className="flex flex-wrap items-baseline justify-between gap-x-2">
          <span className="font-medium">{lead.name}</span>
          <TimeAgo at={lead.created_at} />
        </div>
        <div className="tabular-nums">{lead.phone}</div>
        <div className="flex flex-wrap gap-1">
          <Tag>{statusLabel(lead.status)}</Tag>
          <Tag>{sourceLabel(lead.source)}</Tag>
          {lead.campaign !== null && <Tag>{lead.campaign}</Tag>}
        </div>
      </Link>
    </li>
  );
}
