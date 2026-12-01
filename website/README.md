# FreeMail Website

FreeMail 营销主页的静态站点，部署在 Cloudflare Workers Static Assets。

## 技术栈

- Vite（构建工具）
- 纯 HTML/CSS/TypeScript，无框架
- Cloudflare Workers Static Assets

## 开发

```bash
cd website
npm install
npm run dev
```

开发服务器会在 http://localhost:5173 启动。

## 构建

```bash
npm run build
```

构建产物输出到 `dist/` 目录。

## 预览构建结果

```bash
npm run preview
```

## 部署到 Cloudflare

需要先安装 wrangler 并登录：

```bash
npm install -g wrangler
wrangler login
```

部署：

```bash
npm run build
wrangler deploy
```

站点会部署到 `freemail-site.workers.dev`。如需绑定自定义域名 `mail.cqq.si`，请在 Cloudflare Dashboard 中配置。

## 目录结构

```
website/
├── public/
│   ├── brand/           # 品牌资源（logo、图标、预览图）
│   ├── robots.txt
│   └── sitemap.xml
├── src/
│   ├── style.css        # 样式（与应用设计系统一致）
│   ├── main.ts          # 交互脚本
│   └── index.js         # Cloudflare Workers 入口
├── index.html           # 主页
├── vite.config.ts
├── wrangler.toml        # Cloudflare 配置
└── package.json
```

## 设计

样式基于 FreeMail 应用的设计系统：

- 色彩：浅色模式用暖调纸白 + 钢笔墨水蓝，深色模式用蓝黑底
- 字体：IBM Plex Sans + 系统中文字体
- 圆角：0.5rem 基础，组件使用 1.4x 等倍数
- 航空信封红蓝斜纹作为品牌标识
