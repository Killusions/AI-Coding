const plugin = require("@opencode/plugin");
module.exports = plugin.defineApp((ctx) => require("./forge").register(ctx, true));
