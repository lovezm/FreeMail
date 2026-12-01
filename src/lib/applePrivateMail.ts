import relay from "../../shared/apple-private-mail.json";

/** 仅识别苹果公布的转发专用域；普通 @icloud.com 主邮箱可照常添加。 */
export function isApplePrivateDomain(domain: string): boolean {
  return relay.domains.includes(domain.trim().toLowerCase());
}

export const applePrivateMailHint = relay.loginHint;

/** 显式登记的隐藏地址允许 @icloud.com，但这个后缀本身不表示转发。 */
export function normalizeHiddenAddress(input: string): string | null {
  const address = input.trim().toLowerCase();
  if (!/^[a-z0-9._+-]+@[a-z0-9.]+$/.test(address) || address.length > 254) return null;
  const [local, domain] = address.split("@");
  if (local.length > 64 || local.startsWith(".") || local.endsWith(".") || local.includes("..")) return null;
  return domain === "icloud.com" || isApplePrivateDomain(domain) ? address : null;
}
