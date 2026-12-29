;; Minimal Graphite plugin guest: standalone tool + declarative UI panel.
;; Both exports ignore the bincode request and write a fixed UTF-8 JSON result
;; back to the input pointer.
(module
  (memory (export "memory") 1)
  (data (i32.const 4096) "{\"message\":\"hello from graphite plugin\"}")
  (data (i32.const 5000) "{\"title\":\"Hello 插件\",\"description\":\"来自 plugin.hello-tool 的示例面板\",\"blocks\":[{\"type\":\"heading\",\"text\":\"Hello 插件面板\"},{\"type\":\"text\",\"text\":\"这是由插件 WASM 模块返回、宿主 GPUI 渲染的声明式面板。\"},{\"type\":\"key_value\",\"items\":[{\"key\":\"插件\",\"value\":\"plugin.hello-tool\"},{\"key\":\"动作\",\"value\":\"点击下方按钮会再次调用 panel 导出\"}]},{\"type\":\"button\",\"id\":\"refresh\",\"label\":\"刷新面板\"}]}")
  (func (export "alloc") (param i32) (result i32)
    i32.const 2048)
  (func (export "tool_call") (param $ptr i32) (param $len i32) (result i32)
    (memory.copy
      (local.get $ptr)
      (i32.const 4096)
      (i32.const 40))
    i32.const 40)
  (func (export "panel") (param $ptr i32) (param $len i32) (result i32)
    (memory.copy
      (local.get $ptr)
      (i32.const 5000)
      (i32.const 446))
    i32.const 446))
