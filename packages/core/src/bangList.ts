import bangs from "./bangList.json" with { type: "json" };

export const BANG_LIST_ETAG = bangs.etag;
export const BANG_LIST_GENERATED_AT = bangs.generatedAt;
export const BANG_LIST = bangs.ascii;
export const BANG_LIST_UNICODE = bangs.unicode;
