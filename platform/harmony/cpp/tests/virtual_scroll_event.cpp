// Standalone C++17 test; the virtual wire does not depend on the Harmony SDK.
#include "../reader_virtual_accessibility.h"
#include <cassert>

int main()
{
    using jade::a11y::VirtualWindow;
    VirtualWindow window;
    assert(window.SetEnabled(true));
    window.SetDocument(3);
    const unsigned char label[] = {'a'};
    JmA11yNode node{};
    node.key = {1, 0, 0};
    node.label = label;
    node.labelLength = 1;
    node.rect[2] = 50;
    node.rect[3] = 20;
    node.flags = JmA11yHasRect;
    JmA11yWindow frame{};
    frame.document = 3;
    frame.subscription = window.Lease();
    frame.nodes = &node;
    frame.count = 1;
    frame.flags = JmA11yContinueAfter;
    assert(window.Accept(frame));
    assert(window.Take().has_value());

    assert(window.BeginReveal(3, frame.subscription, node.key, true, 5));
    frame.flags |= JmA11yScrolled | JmA11yHasFocusTarget;
    frame.focusSequence = 5;
    frame.requestedFocus = node.key;
    assert(window.Accept(frame));
    frame.flags = JmA11yContinueAfter;
    frame.focusSequence = 0;
    assert(window.Accept(frame)); // An unchanged repaint must not swallow the receipt.
    const auto event = window.Take();
    assert(event && event->find("\"scrolled\":true") != std::string::npos);
    assert(event->find("\"focusSequence\":\"5\"") != std::string::npos);
    assert(event->find("\"focusBlock\":\"1\"") != std::string::npos);
    assert(window.Accept(frame) && !window.Take());

    frame.flags |= JmA11yScrolled;
    assert(window.Accept(frame));
    window.SetDocument(4);
    frame.document = 4;
    frame.flags = 0;
    assert(window.Accept(frame));
    const auto replacement = window.Take();
    assert(replacement && replacement->find("\"scrolled\":true") == std::string::npos);
}
