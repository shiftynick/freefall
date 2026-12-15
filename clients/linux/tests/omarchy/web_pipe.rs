//! Only the disposable browser launched by /lab/web.sh. No port, URL
//! argument, arbitrary script input or fallback to a desktop keyboard.
use serde_json::{Value, json};
use std::fs::{File, OpenOptions};
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::fs::FileTypeExt;

pub struct FixturePipe {
    reader: BufReader<File>,
    writer: File,
    seq: u32,
    session: Option<String>,
}

impl FixturePipe {
    pub fn attach() -> Self {
        super::omarchy::require_lab();
        let input = File::open("/proc/self/fd/7").unwrap();
        let output = OpenOptions::new().write(true).open("/proc/self/fd/8").unwrap();
        for pipe in [&input, &output] {
            assert!(pipe.metadata().unwrap().file_type().is_fifo());
        }
        let mut browser = Self {
            reader: BufReader::new(input),
            writer: output,
            seq: 0,
            session: None,
        };
        let targets = browser.call("Target.getTargets", json!({"filter":[{"type":"page"}]}));
        let [page] = targets["targetInfos"].as_array().unwrap().as_slice() else {
            panic!("expected a single lab page");
        };
        assert_eq!(page["url"], "file:///lab/web.html");
        assert_eq!(page["attached"], false);
        let session = browser.call(
            "Target.attachToTarget",
            json!({"targetId": page["targetId"], "flatten": true}),
        );
        browser.session = Some(session["sessionId"].as_str().unwrap().into());
        browser
    }

    // Chromium's pipe uses NUL-delimited UTF-8 JSON. Ignore asynchronous
    // protocol events and require the exact request and target session.
    fn call(&mut self, method: &str, params: Value) -> Value {
        self.seq += 1;
        let mut request = json!({"id": self.seq, "method": method, "params": params});
        if let Some(session) = &self.session {
            request["sessionId"] = json!(session);
        }
        let mut data = serde_json::to_vec(&request).unwrap();
        data.push(0);
        self.writer.write_all(&data).unwrap();
        loop {
            data.clear();
            self.reader.by_ref().take(65536).read_until(0, &mut data).unwrap();
            assert_eq!(data.pop(), Some(0), "invalid or closed browser pipe");
            let mut reply: Value = serde_json::from_slice(&data).unwrap();
            if reply["id"] == self.seq {
                assert_eq!(reply["sessionId"].as_str(), self.session.as_deref());
                assert!(reply["result"].is_object(), "fixture browser refused {method}");
                return reply["result"].take();
            }
        }
    }

    /// Retain the DOM object identity, never the password or its value.
    pub fn bind(&mut self, field: &str) -> String {
        let expression = match field {
            "Web name" => "document.getElementById('name')",
            "Web password" => "document.getElementById('password')",
            _ => panic!("not a fixture field"),
        };
        let result = self.call("Runtime.evaluate", json!({"expression": expression}));
        result["result"]["objectId"].as_str().unwrap().into()
    }

    fn check(&mut self, field: &str, focused: bool) -> Result<(), &'static str> {
        // A background document can have an active DOM element without
        // being the foreground window. Check this again after DOM.focus.
        let status = self.call(
            "Runtime.callFunctionOn",
            json!({
                "objectId": field,
                "functionDeclaration": r#"function(focused) {
                if (location.href !== "file:///lab/web.html" || !this.isConnected) return "stale";
                if (this.type === "password") return "protected";
                if (this !== document.getElementById("name") || this.type !== "text" ||
                    this.getAttribute("aria-label") !== "Web name" || this.disabled ||
                    this.readOnly || !this.checkVisibility()) return "denied";
                if (focused && document.activeElement !== this) return "denied";
                return "ok";
            }"#,
                "arguments": [{"value": focused}],
                "returnByValue": true
            }),
        );
        match status["result"]["value"].as_str() {
            Some("ok") => Ok(()),
            Some("protected") => Err("protected"),
            Some("stale") => Err("stale"),
            _ => Err("denied"),
        }
    }

    pub fn insert(&mut self, field: &str, text: &str) -> Result<(), &'static str> {
        self.check(field, false)?;
        self.call("DOM.focus", json!({"objectId":field}));
        self.check(field, true)?;
        self.call("Input.insertText", json!({"text": text}));
        Ok(())
    }
}
