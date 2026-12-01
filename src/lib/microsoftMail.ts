import providers from "../../shared/mail-providers.json";

// 不依赖用户库里可编辑的邮局名称：改名、删预设都不应把微软账号降为密码登录。
const microsoft = providers.filter((p) => p.auth === "microsoft");
export function usesMicrosoftMail(domain: string, host = ""): boolean {
  const normalizedDomain = domain.trim().toLowerCase();
  const normalizedHost = host.trim().toLowerCase().replace(/\.$/, "");
  return microsoft.some((p) => p.domains.includes(normalizedDomain) || p.host === normalizedHost);
}
