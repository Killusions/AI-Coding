const plugin = require("@opencode/plugin");
module.exports = plugin.defineWindow((ctx) => require("./forge").register(ctx, false));
