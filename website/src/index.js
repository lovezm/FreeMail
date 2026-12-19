// Cloudflare Workers static assets entry point
// This is a minimal worker that serves static files from the assets directory
// See: https://developers.cloudflare.com/workers/static-assets/

export default {
  async fetch(request, env) {
    return env.ASSETS.fetch(request);
  },
};
