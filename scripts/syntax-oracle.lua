local function main()
  -- Consumer: committed semantic native-ABI fixtures. Run from the repo root:
  -- nvim --headless -u NONE -l scripts/syntax-oracle.lua SITE
  -- Parser/query load failures abort; rerun only when pins or corpus change.
  local ts = vim.treesitter
  local version = vim.version()
  local site = assert(arg[1], 'expected installed site directory')
  local dir = 'kernel/abi/tests/syntax/corpus/'
  local languages = {
    rust = 'rs', c = 'c', markdown = 'md', markdown_inline = 'md',
    python = 'py', lua = 'lua', toml = 'toml', json = 'json', fipe = 'fipe',
  }
  vim.opt.runtimepath = { site }
  local inventory = {}
  local function read(path)
    local f = assert(io.open(path, 'rb'))
    local text = f:read('*a')
    f:close()
    return text
  end
  local function write(path, text)
    local f = assert(io.open(path, 'wb'))
    f:write(text)
    f:close()
  end
  for lang, suffix in pairs(languages) do
    ts.language.add(lang, { path = site .. '/parser/' .. lang .. '.so' })
    local text = read(dir .. lang .. '.' .. suffix)
    local tree = ts.get_string_parser(text, lang):parse()[1]
    local query = assert(ts.query.get(lang, 'highlights'))
    local predicates = {}
    for _, pattern in pairs(query.info.patterns) do
      for _, predicate in ipairs(pattern) do
        predicates[predicate[1]] = true
      end
    end
    local names = vim.tbl_keys(predicates)
    table.sort(names)
    local listed = #names > 0 and table.concat(names, ',') or '(none)'
    inventory[#inventory + 1] = lang .. '\t' .. listed
    local captures = {}
    for id, node, metadata in query:iter_captures(tree:root(), text) do
      local name = query.captures[id]
      if name:sub(1, 1) ~= '_' then
        local r = ts.get_range(node, text, metadata[id])
        if r[3] < #text and r[6] > 0 then
          captures[#captures + 1] = {
            at = r[3], len = r[6] - r[3], kind = name,
            priority = tonumber(metadata.priority
              or metadata[id] and metadata[id].priority) or 100,
          }
        end
      end
    end
    table.sort(captures, function(a, b)
      if a.at ~= b.at then return a.at < b.at end
      if a.len ~= b.len then return a.len > b.len end
      return a.kind < b.kind
    end)
    local lines = {}
    for _, c in ipairs(captures) do
      lines[#lines + 1] = ('%d\t%d\t%s\t%d\n'):format(
        c.at, c.len, c.kind, c.priority)
    end
    write(dir .. lang .. '.tsv', table.concat(lines))
    print(lang .. ': ' .. #captures .. ' captures')
  end
  table.sort(inventory)
  write(dir .. 'predicates.tsv', table.concat(inventory, '\n') .. '\n')
  write(dir .. 'neovim.txt', tostring(version) .. '\n'
    .. 'Build: ' .. version.build .. '\n'
    .. ('Source tag: v%d.%d.%d\n'):format(
      version.major, version.minor, version.patch))
end
local ok, error = xpcall(main, debug.traceback)
if not ok then
  io.stderr:write(error .. '\n')
  vim.cmd('cquit 1')
end
