local function main()
  -- Consumer: committed semantic native-ABI fixtures. Run from the repo root:
  -- nvim --headless -u NONE -l scripts/syntax-oracle.lua SITE
  -- Parser/query load failures abort; rerun only when pins or corpus change.
  local ts = vim.treesitter
  local foldexpr = require('vim.treesitter._fold').foldexpr
  local pin = 'target/syntax/sources/nvim-treesitter--nvim-treesitter-'
    .. '29212d826054bb2948fa9d3a99eca9bf6a050eb2'
  dofile(pin .. '/plugin/query_predicates.lua')
  local indent = assert(loadfile(pin .. '/lua/nvim-treesitter/indent.lua'))()
  local version = vim.version()
  local site = assert(arg[1], 'expected installed site directory')
  local dir = 'kernel/abi/tests/syntax/corpus/'
  vim.opt.runtimepath = { site }
  local inventory = {}
  local function read(path)
    local f = assert(io.open(path, 'rb'))
    local text = f:read('*a')
    f:close()
    return text
  end
  local function write(path, text)
    if arg[2] == '--check' then
      assert(read(path) == text, 'oracle drift: ' .. path)
      return
    end
    local f = assert(io.open(path, 'wb'))
    f:write(text)
    f:close()
  end
  local object_inventory = {}
  local function objects(parser, text, stem, lang)
    local found, predicates, available = {}, {}, false
    parser:for_each_tree(function(tree, owner)
      local query = ts.query.get(owner:lang(), 'textobjects')
      if not query then return end
      available = true
      for _, pattern in pairs(query.info.patterns) do
        for _, predicate in ipairs(pattern) do
          predicates[predicate[1]] = true
        end
      end
      for _, match, metadata in query:iter_matches(tree:root(), text, 0, -1) do
        for id, nodes in pairs(match) do
          local name = query.captures[id]
          if name:sub(1, 1) ~= '_' then
            local first, last = math.huge, 0
            if type(nodes) ~= 'table' then nodes = { nodes } end
            for _, node in ipairs(nodes) do
              local range = ts.get_range(node, text, metadata[id])
              first, last = math.min(first, range[3]), math.max(last, range[6])
            end
            if first < last then
              found[#found + 1] = {
                at = first, len = last - first, kind = name,
              }
            end
          end
        end
      end
    end)
    table.sort(found, function(a, b)
      if a.at ~= b.at then return a.at < b.at end
      if a.len ~= b.len then return a.len > b.len end
      return a.kind < b.kind
    end)
    local lines = {}
    for _, object in ipairs(found) do
      lines[#lines + 1] = ('%d\t%d\t%s\n'):format(
        object.at, object.len, object.kind)
    end
    write(dir .. stem .. '.objects.tsv', table.concat(lines))
    write(dir .. stem .. '.object-support.txt',
      available and 'present\n' or 'absent\n')
    if stem == lang then
      local names = vim.tbl_keys(predicates)
      table.sort(names)
      object_inventory[#object_inventory + 1] = lang .. '\t'
        .. (#names > 0 and table.concat(names, ',') or '(none)')
    end
    print(stem .. ': ' .. #found .. ' objects')
  end
  local function fold_levels(text, lang, candidates, minimum, maximum)
    local buf = vim.api.nvim_create_buf(false, true)
    vim.api.nvim_set_current_buf(buf)
    ts.language.register(lang, lang)
    vim.bo.filetype = lang
    local lines = vim.split(text, '\n', { plain = true })
    if text:sub(-1) == '\n' then table.remove(lines) end
    if #lines == 0 then lines = { '' } end
    vim.api.nvim_buf_set_lines(buf, 0, -1, false, lines)
    vim.wo.foldminlines, vim.wo.foldnestmax = minimum, maximum
    ts.get_parser(buf, lang):parse(true)
    local needed = false
    for _, candidate in ipairs(candidates) do
      if candidate.last - candidate.first + 1 > minimum then needed = true end
    end
    foldexpr(1)
    if needed then
      assert(vim.wait(2000, function()
        for row in ipairs(lines) do
          if foldexpr(row) ~= '0' then return true end
        end
        return false
      end, 1), 'foldexpr did not complete: ' .. lang)
    end
    local result = {}
    for row in ipairs(lines) do result[#result + 1] = foldexpr(row) end
    vim.api.nvim_buf_delete(buf, { force = true })
    return result
  end
  local function folds(parser, text, stem, lang)
    local found, available = {}, false
    parser:for_each_tree(function(tree, owner)
      local query = ts.query.get(owner:lang(), 'folds')
      if not query then return end
      available = true
      for _, match, metadata in query:iter_matches(tree:root(), text, 0, -1) do
        for id, nodes in pairs(match) do
          if query.captures[id] == 'fold' then
            local first = ts.get_range(nodes[1], text, metadata[id])
            local last = ts.get_range(nodes[#nodes], text, metadata[id])
            if first[3] < last[6] then
              found[#found + 1] = { at = first[3], len = last[6] - first[3],
                first = first[1], last = last[4] - (last[5] == 0 and 1 or 0) }
            end
          end
        end
      end
    end)
    table.sort(found, function(a, b)
      if a.at ~= b.at then return a.at < b.at end
      return a.len > b.len
    end)
    local raw = {}
    for _, candidate in ipairs(found) do
      raw[#raw + 1] = ('%d\t%d\n'):format(candidate.at, candidate.len)
    end
    write(dir .. stem .. '.folds.tsv', table.concat(raw))
    write(dir .. stem .. '.fold-support.txt',
      available and 'present\n' or 'absent\n')
    local defaults = fold_levels(text, lang, found, 1, 20)
    local shallow = fold_levels(text, lang, found, 0, 2)
    local levels = {}
    for row, value in ipairs(defaults) do
      levels[#levels + 1] = ('%d\t%s\t%s\n'):format(
        row - 1, value, shallow[row])
    end
    write(dir .. stem .. '.fold-levels.tsv', table.concat(levels))
    print(stem .. ': fold candidates and every foldexpr line recorded')
  end
  local function indents(text, stem, lang)
    local buf = vim.api.nvim_create_buf(false, true)
    vim.api.nvim_set_current_buf(buf)
    ts.language.register(lang, lang)
    vim.bo.filetype = lang
    local lines = vim.split(text, '\n', { plain = true })
    if text:sub(-1) == '\n' then table.remove(lines) end
    if #lines == 0 then lines = { '' } end
    vim.api.nvim_buf_set_lines(buf, 0, -1, false, lines)
    local parser = ts.get_parser(buf, lang)
    parser:parse(true)
    local found = {}
    for _, options in ipairs({ { 4, 8 }, { 2, 4 } }) do
      vim.bo.shiftwidth, vim.bo.tabstop = unpack(options)
      local columns = {}
      for row in ipairs(lines) do columns[row] = indent.get_indent(row) end
      found[#found + 1] = columns
    end
    local records = {}
    for row in ipairs(lines) do
      local selected, length = lang, math.huge
      parser:for_each_tree(function(tree, owner)
        local root = tree:root()
        if not indent.comment_parsers[owner:lang()]
          and ts.is_in_node_range(root, row - 1, 0)
          and root:byte_length() <= length then
          selected, length = owner:lang(), root:byte_length()
        end
      end)
      local support = ts.query.get(selected, 'indents') and 'present' or 'absent'
      records[#records + 1] = ('%d\t%d\t%d\t%s\t%s\n'):format(
        row - 1, found[1][row], found[2][row], support, selected)
    end
    write(dir .. stem .. '.indents.tsv', table.concat(records))
    local available = ts.query.get(lang, 'indents') ~= nil
    write(dir .. stem .. '.indent-support.txt',
      available and 'present\n' or 'absent\n')
    vim.api.nvim_buf_delete(buf, { force = true })
    print(stem .. ': every indentexpr line recorded')
  end
  for record in read(dir .. 'fixtures.tsv'):gmatch('[^\n]+') do
    local fixture = vim.split(record, '\t', { plain = true })
    local stem, lang, grammar, source, injection = unpack(fixture)
    ts.language.add(lang, { path = site .. '/parser/' .. grammar .. '.so',
      symbol_name = grammar })
    if injection ~= '-' then
      for _, kind in ipairs({ 'textobjects', 'folds', 'indents' }) do
        ts.query.set(lang, kind,
          read(site .. '/queries/' .. grammar .. '/' .. kind .. '.scm'))
      end
      ts.query.set(lang, 'injections', read(dir .. injection))
      ts.query.set(lang, 'highlights', '(number) @number')
    end
    local text = read(dir .. source)
    local parser = ts.get_string_parser(text, lang)
    parser:parse(true)
    if stem:match('^spell%-') then
      assert(not parser:parse(true)[1]:root():has_error(),
        'invalid spell fixture: ' .. stem)
    end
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
    if stem == lang then
      inventory[#inventory + 1] = lang .. '\t' .. listed
    end
    local captures = {}
    parser:for_each_tree(function(tree, owner)
    local highlights = assert(ts.query.get(owner:lang(), 'highlights'))
    for id, node, metadata in highlights:iter_captures(tree:root(), text) do
      local name = highlights.captures[id]
      if name:sub(1, 1) ~= '_' then
        local r = ts.get_range(node, text, metadata[id])
        -- Neovim's highlighter clips captures to the tree's included regions.
        for _, region in ipairs(tree:included_ranges(true)) do
          local first = math.max(r[3], region[3])
          local last = math.min(r[6], region[6])
          if first < last and first < #text and last > 0 then
            captures[#captures + 1] = {
              at = first, len = last - first, kind = name,
              priority = tonumber(metadata.priority
                or metadata[id] and metadata[id].priority) or 100,
            }
          end
        end
      end
    end
    end)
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
    write(dir .. stem .. '.tsv', table.concat(lines))
    print(stem .. ': ' .. #captures .. ' captures')
    local words, comment, literal = {}, false, false
    for first, word, last in text:gmatch('()([%a_][%w_]*)()') do
      local flags = {}
      for _, capture in ipairs(captures) do
        if (capture.kind == 'spell' or capture.kind == 'nospell')
          and capture.at <= first - 1
          and capture.at + capture.len >= last - 1 then
          flags[capture.kind] = true
        end
      end
      if word == 'ordinarycomment' then comment = flags.spell == true end
      if word == 'ordinarystring' then literal = true end
      words[#words + 1] = ('%d\t%d\t%s\t%d\t%d\n'):format(
        first - 1, #word, word, flags.spell and 1 or 0,
        flags.nospell and 1 or 0)
    end
    if stem:match('^spell%-') then
      assert(comment and literal and text:find('https://', 1, true),
        'spell fixture needs a spell comment, literal and URL: ' .. stem)
    end
    write(dir .. stem .. '.spell.tsv', table.concat(words))
    local selected, start, previous = {}, 0, nil
    local row, column = 0, 0
    for byte = 0, #text do
      local next_row, next_column = row, column
      if byte < #text then
        if text:byte(byte + 1) == 10 then
          next_row, next_column = row + 1, 0
        else
          next_column = column + 1
        end
      end
      local name = parser:language_for_range({
        row, column, next_row, next_column,
      }):lang()
      row, column = next_row, next_column
      if previous and previous ~= name then
        selected[#selected + 1] = ('%d\t%d\t%s\n'):format(
          start, byte, previous)
        start = byte
      end
      previous = name
    end
    selected[#selected + 1] = ('%d\t%d\t%s\n'):format(
      start, #text + 1, previous)
    write(dir .. stem .. '.languages.tsv', table.concat(selected))
    objects(parser, text, stem, lang)
    folds(parser, text, stem, lang)
    indents(text, stem, lang)
  end
  table.sort(inventory)
  table.sort(object_inventory)
  write(dir .. 'objects-predicates.tsv',
    table.concat(object_inventory, '\n') .. '\n')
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
