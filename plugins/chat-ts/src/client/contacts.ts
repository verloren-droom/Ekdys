export const createGroup = "create-group";
export const addContacts = "add-contacts";
export const categoryId = "search-category";
export const closeId = "close-dialog";
export const withdrawJoin = "withdraw-group-request";
export const syncRequests = "sync-friend-requests";
export const receivedRequests = "received-friend-requests";
export const sentRequests = "sent-friend-requests";
export const moreFriends = "more-friends";
export const moreRequests = "more-requests";
export const withdrawFriend = "withdraw-friend-request";
export const moreContacts = "more-contact-results";
export const acceptContact = "accept-contact";
export const declineContact = "decline-contact";
export const contactActions = {
  "request-friend": "requestFriend", [withdrawFriend]: "withdrawFriendRequest",
  [acceptContact]: "accept", [declineContact]: "decline",
  "join-group": "requestJoin", [withdrawJoin]: "withdrawGroupRequest", "save-group": "saveGroup",
} as const;
export type ContactAction = keyof typeof contactActions;
export type ContactCategory = "users"|"groups";
export type RequestDirection = "incoming" | "outgoing";

export type Form = {
  page: typeof createGroup;
  friends: { peer: string; name: string }[];
  selected: number[];
  group: string;
  next: string | null;
} | {
  page: typeof addContacts;
  category: ContactCategory;
  search?: { query: string; results: Contact[]; next: string | null }
};
export type Contact = {
  kind: "contact"; target: string; status: string; invitation: number | null; name: string;
  withdrawalRejected?: true;
  friendNotice?: "friendRequestWithdrawn" | "friendRequestChanged";
};
type RequestNotice = NonNullable<Contact["friendNotice"]>;
export type Requests = {
  kind: "requests"; direction: RequestDirection;
  entries: {peer: string; invitation: number; name: string}[]; next: string | null;
  notice?: RequestNotice;
};
export type FormState = Form | Contact | Requests;
export type GroupForm = Extract<Form, {page: typeof createGroup}>;
export type SearchForm = Extract<Form, {page: typeof addContacts}>;
export const friendId = (index: number) => "f" + index;

export function availableContactActions(contact: Contact): ContactAction[] {
  if (contact.friendNotice) return [];
  switch (contact.status) {
    case "none": return ["request-friend"];
    case "outgoing": return [withdrawFriend];
    case "incoming":
    case "invited": return [acceptContact, declineContact];
    case "available": return ["join-group"];
    case "requested": return contact.withdrawalRejected ? [] : [withdrawJoin];
    case "member": return ["save-group"];
    default: return [];
  }
}
