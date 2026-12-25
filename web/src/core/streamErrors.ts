export class StreamExpired extends Error {}
export class InvalidTopic extends Error {}
export class AccessDenied extends Error {
  constructor(readonly code: string) { super(code); }
}
