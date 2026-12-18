#ifndef JADEMARKDOWN_READER_ACCESSIBILITY_H
#define JADEMARKDOWN_READER_ACCESSIBILITY_H

#include <array>
#include <arkui/native_type.h>
#include <ace/xcomponent/native_interface_xcomponent.h>
#include <cstdint>
#include <functional>
#include <memory>
#include <optional>
#include <string>
#include <vector>

namespace jade::a11y {

struct SourceKey {
    uint64_t block;
    uint64_t part;
    uint64_t fragment = 0;
    bool operator==(const SourceKey&) const = default;
};

enum class Role : uint8_t { Text, Heading, Link, Button, Image, ListItem, Table, Cell, Task, Code, Separator, CodeTitle, Quote };
enum class Action : uint8_t { None, Activate, Copy };
enum class Command : uint8_t {
    RequestSnapshot, Activate, Copy, RevealBefore, RevealAfter, PageUp, PageDown, Focused, FocusCleared
};

struct Request {
    uint64_t document;
    SourceKey key;
    Command command;
};

struct Node {
    SourceKey key;
    std::optional<SourceKey> parent;
    Role role = Role::Text;
    std::string label;
    std::string description;
    // Clipped, physical pixels within the renderer surface; screen translation is platform-owned.
    std::optional<std::array<int32_t, 4>> rect;
    uint8_t headingLevel = 0;
    int8_t checked = -1;
    Action action = Action::None;
    bool operator==(const Node&) const = default;
};

struct Window {
    uint64_t document = 0;
    int32_t width = 0;
    int32_t height = 0;
    bool canGoBack = false;
    bool canGoForward = false;
    bool revealComplete = false;
    bool scrolled = false;
    std::optional<SourceKey> requestedFocus;
    std::vector<Node> nodes;
};

class Bridge final {
public:
    struct State;
    using PostRequest = std::function<bool(const Request&)>;
    Bridge();
    ~Bridge();
    Bridge(const Bridge&) = delete;
    Bridge& operator=(const Bridge&) = delete;

    // Attachment, geometry and event delivery belong to the ArkUI thread.
    bool Attach(const std::string& componentId, PostRequest post, ArkUI_NodeHandle supplied = nullptr, OH_NativeXComponent* native = nullptr);
    void Detach();
    void SetDocument(uint64_t generation);
    void RefreshPosition();
    void SetPosition(int32_t x, int32_t y);
    void SetEnabled(bool enabled);
    void ScrollComplete();
    void Publish(Window frame);
    void ReportFocus(const Request& request);
    bool Requested() const;

private:
    std::shared_ptr<State> state_;
};

}  // namespace jade::a11y
#endif
