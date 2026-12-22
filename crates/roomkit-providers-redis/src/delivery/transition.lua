local pending = redis.call('XPENDING', KEYS[1], ARGV[1], ARGV[2], ARGV[2], 1)
if #pending == 0 or pending[1][2] ~= ARGV[3] then return 0 end
if ARGV[4] ~= '' then
    if ARGV[6] ~= '' then
        local now = redis.call('TIME')
        local due = tonumber(now[1]) * 1000 + math.floor(tonumber(now[2]) / 1000)
        redis.call('ZADD', KEYS[2], due + tonumber(ARGV[6]), ARGV[4])
    elseif tonumber(ARGV[5]) > 0 then
        redis.call('XADD', KEYS[2], 'MAXLEN', '~', ARGV[5], '*', 'data', ARGV[4])
    else
        redis.call('XADD', KEYS[2], '*', 'data', ARGV[4])
    end
end
redis.call('XACK', KEYS[1], ARGV[1], ARGV[2])
redis.call('XDEL', KEYS[1], ARGV[2])
return 1
