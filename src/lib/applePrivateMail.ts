import relay from "../../shared/apple-private-mail.json";

/** 仅识别苹果公布的转发专用域；普通 @icloud.com 主邮箱可照常添加。 */
export function isApplePrivateDomain(domain: string): boolean {
  return relay.domains.includes(domain.trim().toLowerCase());
}

export const applePrivateMailHint = relay.loginHint;
